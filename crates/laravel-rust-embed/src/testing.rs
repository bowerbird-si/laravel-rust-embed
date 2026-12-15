//! Testing fake for applications that extract link previews with [`EmbedClient`].
//!
//! A fake can only be installed when `APP_ENV=testing`.
//!
//! ```
//! use laravel_rust_embed::testing;
//!
//! # async fn example() -> laravel::Result<()> {
//! let fake = testing::fake().await?;
//! fake.stub_html("https://example.com/post", "<title>Stubbed</title>");
//! # Ok(())
//! # }
//! ```

use std::collections::BTreeMap;

use laravel_rust_embed_core::{BlockReason, EmbedError, Metadata};

use crate::EmbedClient;

#[derive(Debug, Clone)]
pub(crate) enum StubEntry {
    Metadata(Box<Metadata>),
    Html(String),
    Error(FakeErrorKind),
}

#[derive(Debug, Clone)]
pub(crate) enum FakeErrorKind {
    Blocked(BlockReason),
    Network(String),
}

impl FakeErrorKind {
    fn into_error(self) -> EmbedError {
        match self {
            Self::Blocked(reason) => EmbedError::blocked(reason),
            Self::Network(message) => EmbedError::Network { message, code: 7 },
        }
    }
}

pub(crate) enum ResolvedStub {
    Metadata(Box<Metadata>),
    Html(String),
    Error(EmbedError),
    NotFound,
}

#[derive(Debug, Clone)]
pub(crate) struct FakeState {
    pub(crate) generation: u64,
    stubs: BTreeMap<String, StubEntry>,
    default_html: Option<String>,
    pub(crate) fetched: Vec<String>,
}

impl FakeState {
    pub(crate) fn new(generation: u64) -> Self {
        Self {
            generation,
            stubs: BTreeMap::new(),
            default_html: None,
            fetched: Vec::new(),
        }
    }

    pub(crate) fn lookup(&self, url: &str) -> ResolvedStub {
        if let Some(entry) = self.stubs.get(url) {
            return match entry {
                StubEntry::Metadata(m) => ResolvedStub::Metadata(m.clone()),
                StubEntry::Html(h) => ResolvedStub::Html(h.clone()),
                StubEntry::Error(e) => ResolvedStub::Error(e.clone().into_error()),
            };
        }
        if let Some(ref html) = self.default_html {
            return ResolvedStub::Html(html.clone());
        }
        ResolvedStub::NotFound
    }
}

/// Handle to the embed fake installed on an application's [`EmbedClient`].
#[derive(Debug, Clone)]
pub struct EmbedFake {
    client: EmbedClient,
    generation: u64,
}

impl EmbedFake {
    /// Registers an exact [`Metadata`] stub for `url`.
    pub fn stub(&self, url: impl Into<String>, metadata: Metadata) -> &Self {
        let url = url.into();
        self.client.mutate_fake(self.generation, |state| {
            state.stubs.insert(url, StubEntry::Metadata(Box::new(metadata)));
        });
        self
    }

    /// Registers an HTML document stub for `url` (parsed through the real metadata extractor).
    pub fn stub_html(&self, url: impl Into<String>, html: impl Into<String>) -> &Self {
        let url = url.into();
        let html = html.into();
        self.client.mutate_fake(self.generation, |state| {
            state.stubs.insert(url, StubEntry::Html(html));
        });
        self
    }

    /// Registers a default HTML document returned for any URL without an explicit stub.
    pub fn stub_default_html(&self, html: impl Into<String>) -> &Self {
        let html = html.into();
        self.client.mutate_fake(self.generation, |state| {
            state.default_html = Some(html);
        });
        self
    }

    /// Registers a blocked-request error stub for `url`.
    pub fn stub_blocked(&self, url: impl Into<String>, reason: BlockReason) -> &Self {
        let url = url.into();
        self.client.mutate_fake(self.generation, |state| {
            state
                .stubs
                .insert(url, StubEntry::Error(FakeErrorKind::Blocked(reason)));
        });
        self
    }

    /// Registers a network error stub for `url`.
    pub fn stub_network_error(&self, url: impl Into<String>, message: impl Into<String>) -> &Self {
        let url = url.into();
        let message = message.into();
        self.client.mutate_fake(self.generation, |state| {
            state
                .stubs
                .insert(url, StubEntry::Error(FakeErrorKind::Network(message)));
        });
        self
    }

    /// Returns all URLs requested through this fake, in order.
    #[must_use]
    pub fn fetched(&self) -> Vec<String> {
        self.client.fetched(self.generation)
    }

    /// Panics unless `url` was requested at least once.
    #[track_caller]
    pub fn assert_fetched(&self, url: &str) -> &Self {
        let fetched = self.fetched();
        assert!(
            fetched.iter().any(|u| u == url),
            "expected EmbedFake to fetch '{url}', fetched: {fetched:?}"
        );
        self
    }

    /// Panics unless the fake recorded exactly `count` fetches.
    #[track_caller]
    pub fn assert_fetched_times(&self, count: usize) -> &Self {
        let fetched = self.fetched();
        assert_eq!(
            fetched.len(),
            count,
            "expected EmbedFake to record {count} fetch(es), got {}: {fetched:?}",
            fetched.len()
        );
        self
    }

    /// Panics unless no URLs were requested.
    #[track_caller]
    pub fn assert_nothing_fetched(&self) -> &Self {
        self.assert_fetched_times(0)
    }
}

/// Installs an embed fake on the current application's [`EmbedClient`].
///
/// Refuses outside `APP_ENV=testing` so a fake cannot disable live SSRF-safe fetching in
/// production.
///
/// # Errors
///
/// Returns an error if [`EmbedClient`] is not registered or `APP_ENV` is not `testing`.
pub async fn fake() -> laravel::Result<EmbedFake> {
    let client = (*laravel::resolve::<EmbedClient>().await?).clone();
    if !matches!(
        laravel::config().app.env,
        laravel::config::app::Environment::Testing
    ) {
        return Err(laravel::abort_with(
            500,
            "the embed fake can only be installed in the testing environment (APP_ENV=testing)",
        ));
    }
    let generation = client.install_fake();
    Ok(EmbedFake { client, generation })
}

/// Removes any installed fake so requests use the real [`EmbedClient`] again.
///
/// # Errors
///
/// Returns an error if [`EmbedClient`] is not registered.
pub async fn restore() -> laravel::Result<()> {
    let client = (*laravel::resolve::<EmbedClient>().await?).clone();
    client.clear_fake();
    Ok(())
}
