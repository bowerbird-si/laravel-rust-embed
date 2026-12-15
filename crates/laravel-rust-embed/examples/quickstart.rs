//! Quick start example compiled in CI (`scripts/kit ci examples`).

use laravel::Application;
use laravel_rust_embed::{Embed, EmbedServiceProvider, HttpResponse};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Register the service provider on a Laravel for Rust application:
    let _app_builder = Application::configure().with_providers(|providers| {
        providers.add(EmbedServiceProvider::new());
    });

    // 2. Or extract link-preview metadata directly (here from an in-memory HTML document):
    let html = r#"<!doctype html>
    <html lang="en">
      <head>
        <title>Rust Link Preview</title>
        <meta property="og:title" content="Example Article">
        <meta property="og:description" content="Extracted with laravel-rust-embed.">
        <meta property="og:image" content="/media/cover.jpg">
      </head>
      <body></body>
    </html>"#;

    let embed = Embed::new();
    let info = embed
        .extract_response(
            "https://example.com/articles/rust-embed",
            HttpResponse::html(html.as_bytes().to_vec()),
        )
        .await?;

    println!("title: {:?}", info.title());
    println!("description: {:?}", info.description());
    println!("image: {:?}", info.image());
    println!("provider: {}", info.provider_name());
    Ok(())
}
