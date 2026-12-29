#![allow(clippy::expect_used, clippy::unwrap_used)]

//! Security boundary tests: SSRF blocking, zoned IPv6 rejection, DNS pinning, redirect hop
//! validation, cross-origin credential stripping, response size caps, timeout caps, bounded
//! JSON-LD/XML parsing, and scoped provider credentials.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use laravel_rust_embed_core::{
    BlockReason, Crawler, Embed, EmbedError, ExtractorFactory, HttpClient, HttpClientConfig, HttpRequest,
    HttpResponse, IpClassifier, JsonLdExpander, SafeHttpClient, Settings, UrlPolicy, parse_oembed_xml,
};

#[tokio::test]
async fn zoned_ipv6_is_blocked_without_dns() {
    let policy = UrlPolicy::default().with_resolver(|_| {
        panic!("DNS resolver must not be called for zoned IPv6 literal");
    });

    for url in [
        "http://[fe80::1%eth0]/",
        "http://[fe80::1%25eth0]/",
        "http://[::1%lo]/",
    ] {
        let err = policy
            .validate(url)
            .await
            .expect_err(&format!("zoned IPv6 must be blocked: {url}"));
        assert_eq!(err.block_reason(), Some(BlockReason::Host), "url: {url}");
    }

    assert!(!IpClassifier::is_public("fe80::1%eth0"));
    assert_eq!(IpClassifier::canonical("fe80::1%eth0"), None);
}

#[tokio::test]
async fn blocked_error_message_never_leaks_resolved_ip() {
    let policy = UrlPolicy::default().with_resolver(|_| vec!["8.8.8.8".to_owned(), "10.23.45.67".to_owned()]);
    let err = policy
        .validate("https://example.com/")
        .await
        .expect_err("mixed lookup must be blocked");
    let msg = err.to_string();
    assert!(!msg.contains("10.23.45.67"), "leaked private IP: {msg}");
    assert!(!msg.contains("8.8.8.8"), "leaked public IP: {msg}");
    assert_eq!(err.block_reason(), Some(BlockReason::NonPublicAddress));
}

#[tokio::test]
async fn redirect_hop_to_private_ip_is_blocked() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();

    tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let resp = "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });

    // Initial host `allowed.example.test` is explicitly allowlisted, but the redirect target
    // `169.254.169.254` is NOT allowlisted and must be blocked on hop 2.
    let policy = UrlPolicy::default()
        .with_allowed_hosts(["allowed.example.test"])
        .with_resolver(|host| {
            if host == "allowed.example.test" {
                vec!["127.0.0.1".to_owned()]
            } else {
                Vec::new()
            }
        });

    let client = SafeHttpClient::new(HttpClientConfig::new().with_url_policy(policy));
    let crawler = Crawler::with_safe_client(client);
    let embed = Embed::with_parts(crawler, ExtractorFactory::new());

    let err = embed
        .get(&format!("http://allowed.example.test:{port}/start"))
        .await
        .expect_err("redirect to metadata IP must be blocked");
    assert_eq!(err.block_reason(), Some(BlockReason::NonPublicAddress));
}

#[tokio::test]
async fn dns_rebinding_resolver_is_only_called_once_per_hop() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();

    tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let body = "<html><head><title>Pinned</title></head></html>";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);

    let policy = UrlPolicy::default()
        .allow_private_networks()
        .with_resolver(move |_| {
            let n = calls_ref.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                vec!["127.0.0.1".to_owned()]
            } else {
                // If a second resolution ever happened during connect, this would fail.
                vec!["10.255.255.254".to_owned()]
            }
        });

    let client = SafeHttpClient::new(HttpClientConfig::new().with_url_policy(policy));
    let crawler = Crawler::with_safe_client(client);
    let embed = Embed::with_parts(crawler, ExtractorFactory::new());

    let info = embed
        .get(&format!("http://rebind.example.test:{port}/"))
        .await
        .expect("pinned connection succeeds");
    assert_eq!(info.title(), Some("Pinned"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "DNS must be resolved exactly once per hop"
    );
}

#[tokio::test]
async fn response_body_is_capped_at_max_response_bytes() {
    for length in ["Content-Length: 65536\r\n", ""] {
        check_response_limit(length).await;
    }
}

async fn check_response_limit(length: &'static str) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();

    tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let payload = "A".repeat(64 * 1024);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{length}Connection: close\r\n\r\n{payload}"
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });

    let policy = UrlPolicy::default()
        .allow_private_networks()
        .with_resolver(|_| vec!["127.0.0.1".to_owned()]);
    let client = SafeHttpClient::new(
        HttpClientConfig::new()
            .with_url_policy(policy)
            .with_max_response_bytes(1024),
    );
    let resp = client
        .send(HttpRequest::get(format!("http://cap.example.test:{port}/")))
        .await
        .expect_err("oversized response");
    assert!(matches!(resp, EmbedError::ResponseTooLarge { limit: 1024 }));
}

#[tokio::test]
async fn slow_server_hits_timeout_cap() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();

    tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    let policy = UrlPolicy::default()
        .allow_private_networks()
        .with_resolver(|_| vec!["127.0.0.1".to_owned()]);
    let client = SafeHttpClient::new(
        HttpClientConfig::new()
            .with_url_policy(policy)
            .with_timeout(Duration::from_millis(150)),
    );
    let err = client
        .send(HttpRequest::get(format!("http://slow.example.test:{port}/")))
        .await
        .expect_err("slow response must time out");
    assert!(
        matches!(err, EmbedError::Timeout { .. }),
        "expected Timeout, got {err}"
    );
}

#[derive(Clone)]
struct RecordingMockClient {
    recorded: Arc<Mutex<Vec<HttpRequest>>>,
}

#[async_trait]
impl HttpClient for RecordingMockClient {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, EmbedError> {
        self.recorded.lock().expect("lock").push(request.clone());
        if request.url.starts_with("https://api.twitter.com/") {
            return Ok(HttpResponse::new(
                200,
                vec![("content-type".to_owned(), "application/json".to_owned())],
                br#"{"data":{"text":"Hello"},"includes":{"users":[{"name":"Jane"}]}}"#.to_vec(),
            ));
        }
        Ok(HttpResponse::html(
            "<html><head><title>Page</title></head></html>",
        ))
    }
}

#[tokio::test]
async fn twitter_token_is_scoped_and_never_leaks_to_other_origins() {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let client = RecordingMockClient {
        recorded: Arc::clone(&recorded),
    };
    let policy = UrlPolicy::default().with_resolver(|_| vec!["93.184.216.34".to_owned()]);
    let crawler = Crawler::with_client(Arc::new(client), policy);

    let settings = Settings::new().with("twitter:token", json!("secret-twitter-token"));
    let embed = Embed::with_parts(crawler, ExtractorFactory::with_settings(settings));

    let _ = embed
        .get("https://twitter.com/exampleuser/status/123456")
        .await
        .expect("twitter extract");
    let _ = embed
        .get("https://other.example.com/article")
        .await
        .expect("other extract");

    let reqs = recorded.lock().expect("lock");
    let twitter_api_req = reqs
        .iter()
        .find(|r| r.url.starts_with("https://api.twitter.com/"))
        .expect("twitter api request");
    assert_eq!(
        twitter_api_req.header("authorization"),
        Some("Bearer secret-twitter-token")
    );

    for req in reqs
        .iter()
        .filter(|r| !r.url.starts_with("https://api.twitter.com/"))
    {
        assert_eq!(
            req.header("authorization"),
            None,
            "Twitter bearer token must never be sent to {}",
            req.url
        );
    }
}

#[test]
fn jsonld_expander_enforces_nesting_depth_limit() {
    let mut nested = json!({"@context": "https://schema.org", "name": "leaf"});
    for _ in 0..80 {
        nested = json!({"@context": "https://schema.org", "about": nested});
    }
    let err = JsonLdExpander::expand(&nested).expect_err("deeply nested JSON-LD must error");
    assert!(err.to_string().contains("depth"));
}

#[test]
fn oembed_xml_rejects_entity_expansion_and_doctype_subsets() {
    let payload = r#"<!DOCTYPE lolz [
        <!ENTITY lol "lol">
        <!ENTITY lol2 "&lol;&lol;&lol;&lol;">
    ]><oembed><title>&lol2;</title></oembed>"#;
    let parsed = parse_oembed_xml(payload);
    assert!(parsed.is_empty(), "inline DTD entity subset must be rejected");

    let ok = parse_oembed_xml(
        r#"<!DOCTYPE oembed><oembed><title>Safe &amp; Sound</title><html><![CDATA[<iframe></iframe>]]></html></oembed>"#,
    );
    assert_eq!(ok.get("title").and_then(Value::as_str), Some("Safe & Sound"));
    assert_eq!(ok.get("html").and_then(Value::as_str), Some("<iframe></iframe>"));
}

#[tokio::test]
async fn request_budget_includes_resolution() {
    struct WaitingResolver;
    impl laravel_rust_embed_core::DnsResolver for WaitingResolver {
        fn resolve<'a>(
            &'a self,
            _: &'a str,
        ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<std::net::IpAddr>, EmbedError>> + Send + 'a>>
        {
            Box::pin(std::future::pending())
        }
    }
    let policy = UrlPolicy::default().with_dns_resolver(Arc::new(WaitingResolver));
    let client = SafeHttpClient::new(
        HttpClientConfig::default()
            .with_url_policy(policy)
            .with_timeout(Duration::from_millis(20)),
    );
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        client.send(HttpRequest::get("https://news.example.com/")),
    )
    .await
    .expect("request must finish");
    assert!(matches!(result, Err(EmbedError::Timeout { .. })));
}

#[tokio::test]
async fn validated_addresses_preserve_resolver_order() {
    let policy =
        UrlPolicy::default().with_resolver(|_| ["8.8.8.8", "1.1.1.1", "8.8.8.8"].map(str::to_owned).to_vec());
    let target = policy.validate("https://news.example.com/").await.unwrap();
    let addresses: Vec<_> = target.ips.iter().map(ToString::to_string).collect();
    assert_eq!(addresses, ["8.8.8.8", "1.1.1.1"]);
    let literal = policy.validate("https://8.8.8.8/").await.unwrap();
    assert_eq!(literal.ips, &target.ips[..1]);
}

#[test]
fn address_table() {
    for row in include_str!("addresses.txt").lines() {
        let (ip, public) = row.split_once(' ').unwrap();
        assert_eq!(IpClassifier::is_public(ip), public == "true", "{ip}");
    }
}

#[tokio::test]
async fn request_length() {
    let policy = UrlPolicy::default().with_resolver(|_| vec!["8.8.8.8".to_owned()]);
    let mut url = "https://example.com/".to_owned();
    url.push_str(&"a".repeat(8192 - url.len()));
    assert!(policy.validate(&url).await.is_ok());
    url.push('b');
    assert!(policy.validate(&url).await.is_err());
}

#[tokio::test]
async fn request_diagnostics() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        drop(listener.accept().await);
    });
    let client = SafeHttpClient::new(
        HttpClientConfig::new().with_url_policy(UrlPolicy::default().allow_private_networks()),
    );
    let err = client
        .send(HttpRequest::get(format!("http://{addr}/?v=sample_marker#part")))
        .await
        .unwrap_err();
    assert!(!format!("{err:?} {err}").contains("sample_marker"));
}

#[test]
fn request_format() {
    let mut settings = Settings::default();
    settings.set("twitter:token", json!("sample_marker"));
    let mut request = HttpRequest::get("https://example.com/?v=sample_marker");
    request.set_header("Authorization", "sample_marker");
    assert!(!format!("{settings:?} {request:?}").contains("sample_marker"));
}
