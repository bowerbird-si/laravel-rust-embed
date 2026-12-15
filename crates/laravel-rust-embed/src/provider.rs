//! Service provider registering [`EmbedConfig`] and [`EmbedClient`] in a Laravel for Rust app.

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

use crate::{EmbedClient, EmbedConfig};

/// Registers the `embed` configuration section and [`EmbedClient`] singleton.
///
/// ```
/// use laravel::Application;
/// use laravel_rust_embed::EmbedServiceProvider;
///
/// let _builder = Application::configure().with_providers(|providers| {
///     providers.add(EmbedServiceProvider::new());
/// });
/// ```
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct EmbedServiceProvider;

impl EmbedServiceProvider {
    /// Creates the service provider.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl ServiceProvider for EmbedServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.singleton(|app: Container| async move {
            let config = app.config().section::<EmbedConfig>().clone();
            EmbedClient::new(config).map_err(|error| laravel::abort_with(500, error.to_string()))
        });
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let config = app.config().section::<EmbedConfig>();
        config
            .validate()
            .map_err(|error| laravel::abort_with(500, error.to_string()))?;
        app.resolve::<EmbedClient>().await?;
        Ok(())
    }
}
