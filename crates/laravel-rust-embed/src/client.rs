//! Laravel-managed embed client singleton with testing fake support.

use std::sync::{Arc, Mutex};

use laravel_rust_embed_core::{Embed, EmbedError, Extractor, HttpResponse, Metadata};

use crate::config::{ConfigError, EmbedConfig};
use crate::testing::FakeState;

struct ClientInner {
    config: EmbedConfig,
    embed: Embed,
    fake: Mutex<Option<FakeState>>,
    next_generation: Mutex<u64>,
}

/// Thread-safe embed extraction client registered in the Laravel container by
/// [`EmbedServiceProvider`](crate::EmbedServiceProvider).
#[derive(Clone)]
pub struct EmbedClient {
    inner: Arc<ClientInner>,
}

impl std::fmt::Debug for EmbedClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbedClient")
            .field("config", &self.inner.config)
            .finish_non_exhaustive()
    }
}

impl EmbedClient {
    /// Creates a new [`EmbedClient`] from validated [`EmbedConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when `config` fails validation.
    pub fn new(config: EmbedConfig) -> Result<Self, ConfigError> {
        let embed = config.to_embed()?;
        Ok(Self {
            inner: Arc::new(ClientInner {
                config,
                embed,
                fake: Mutex::new(None),
                next_generation: Mutex::new(0),
            }),
        })
    }

    /// Creates an [`EmbedClient`] wrapping a pre-built core [`Embed`] instance.
    #[must_use]
    pub fn from_embed(config: EmbedConfig, embed: Embed) -> Self {
        Self {
            inner: Arc::new(ClientInner {
                config,
                embed,
                fake: Mutex::new(None),
                next_generation: Mutex::new(0),
            }),
        }
    }

    /// Returns the active [`EmbedConfig`].
    #[must_use]
    pub fn config(&self) -> &EmbedConfig {
        &self.inner.config
    }

    /// Returns the underlying core [`Embed`] instance.
    #[must_use]
    pub fn embed(&self) -> &Embed {
        &self.inner.embed
    }

    /// Fetches `url` and returns its extracted [`Metadata`] snapshot.
    ///
    /// If a testing fake is active (`testing::fake()`), serves the stubbed outcome instead of
    /// touching the network.
    ///
    /// # Errors
    ///
    /// Returns [`EmbedError`] if validation, fetching, or a stubbed error fails.
    pub async fn get(&self, url: &str) -> Result<Metadata, EmbedError> {
        if let Some(fake_outcome) = self.try_fake_get(url).await {
            return fake_outcome;
        }
        let extractor = self.inner.embed.get(url).await?;
        Ok(extractor.into_metadata())
    }

    /// Fetches `url` and returns the full [`Extractor`] (including [`Document`](crate::Document),
    /// [`Metas`](crate::Metas), [`OEmbed`](crate::OEmbed), and [`LinkedData`](crate::LinkedData)).
    ///
    /// # Errors
    ///
    /// Returns [`EmbedError`] if validation or fetching fails.
    pub async fn get_extractor(&self, url: &str) -> Result<Extractor, EmbedError> {
        self.inner.embed.get(url).await
    }

    /// Fetches multiple URLs concurrently and returns their [`Metadata`] snapshots in order.
    ///
    /// # Errors
    ///
    /// Returns the first [`EmbedError`] encountered.
    pub async fn get_multi<I, S>(&self, urls: I) -> Result<Vec<Metadata>, EmbedError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let owned: Vec<String> = urls.into_iter().map(|u| u.as_ref().to_owned()).collect();
        if self.has_fake() {
            let mut out = Vec::with_capacity(owned.len());
            for u in &owned {
                out.push(self.get(u).await?);
            }
            return Ok(out);
        }
        let extractors = self.inner.embed.get_multi(&owned).await?;
        Ok(extractors.into_iter().map(Extractor::into_metadata).collect())
    }

    /// Extracts [`Metadata`] directly from an HTML string without fetching the initial URL.
    ///
    /// # Errors
    ///
    /// Returns [`EmbedError::InvalidUrl`] if `url` is not a valid URL.
    pub async fn extract_html(&self, url: &str, html: &str) -> Result<Metadata, EmbedError> {
        let extractor = self
            .inner
            .embed
            .extract_response(url, HttpResponse::html(html.as_bytes().to_vec()))
            .await?;
        Ok(extractor.into_metadata())
    }

    fn has_fake(&self) -> bool {
        self.inner
            .fake
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    async fn try_fake_get(&self, url: &str) -> Option<Result<Metadata, EmbedError>> {
        let stub = {
            let mut guard = self.inner.fake.lock().ok()?;
            let state = guard.as_mut()?;
            state.fetched.push(url.to_owned());
            state.lookup(url)
        };

        match stub {
            crate::testing::ResolvedStub::Metadata(meta) => Some(Ok(*meta)),
            crate::testing::ResolvedStub::Html(html) => Some(self.extract_html(url, &html).await),
            crate::testing::ResolvedStub::Error(err) => Some(Err(err)),
            crate::testing::ResolvedStub::NotFound => Some(Err(EmbedError::Network {
                message: "no fake stub registered for request".to_owned(),
                code: 6,
            })),
        }
    }

    pub(crate) fn install_fake(&self) -> u64 {
        let generation = {
            let mut gen_guard = match self.inner.next_generation.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            *gen_guard += 1;
            *gen_guard
        };
        let mut fake_guard = match self.inner.fake.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *fake_guard = Some(FakeState::new(generation));
        generation
    }

    pub(crate) fn clear_fake(&self) {
        let mut fake_guard = match self.inner.fake.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *fake_guard = None;
    }

    pub(crate) fn mutate_fake(&self, generation: u64, f: impl FnOnce(&mut FakeState)) {
        let mut fake_guard = match self.inner.fake.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(state) = fake_guard.as_mut()
            && state.generation == generation
        {
            f(state);
        }
    }

    pub(crate) fn fetched(&self, generation: u64) -> Vec<String> {
        let fake_guard = match self.inner.fake.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        match fake_guard.as_ref() {
            Some(state) if state.generation == generation => state.fetched.clone(),
            _ => Vec::new(),
        }
    }
}
