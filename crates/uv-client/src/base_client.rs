mod artifact;

use std::env;
use std::fmt::{Debug, Write};
use std::num::ParseIntError;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTimeError};

use anyhow::Chain;
use http::Extensions;
use thiserror::Error;
use tracing::{debug, warn};
use uv_reqwest::{Certificate, Client, ClientBuilder, NoProxy, Proxy, Request, Response};
use uv_reqwest_middleware::{ClientWithMiddleware, Middleware, Next, RequestBuilder};
use uv_reqwest_retry::Jitter;
use uv_reqwest_retry::policies::ExponentialBackoff;

use uv_auth::{
    AuthMiddleware, AuthenticatedListing, Credentials, CredentialsCache, CredentialsFromUrlError,
    CredentialsPrompt, IndexSession, Indexes,
};
use uv_configuration::ProxyUrlKind;
use uv_configuration::{Concurrency, KeyringProviderType, ProxyUrl, TrustedHost};
use uv_distribution_types::IndexCredentialsError;
use uv_errors::{Hinted, Hints};
use uv_git::GitHttpSettings;
use uv_pep508::MarkerEnvironment;
use uv_platform::{LinuxDistributionId, LinuxOsRelease};
use uv_platform_tags::Platform;
use uv_preview::{Preview, PreviewFeature};
use uv_redacted::SafeUrl;
use uv_redacted::policy::SerializationPolicy;
use uv_static::EnvVars;
use uv_threads::min_stack_size;
use uv_version::version;
use uv_warnings::warn_user_once_with_chain;

use crate::linehaul::LineHaul;
use crate::middleware::{AzureStorageMiddleware, OfflineMiddleware, StatusCodeMiddleware};
use crate::retry::RetryBudget;
use crate::tls::{Certificates, read_identity};
use crate::{Connectivity, MetadataRangeRequest, RetriableError, RetryState, UvRetryMiddleware};

pub const DEFAULT_RETRIES: u32 = 3;

/// Maximum number of redirects to follow before giving up.
///
/// This is the default used by [`reqwest`].
pub const DEFAULT_MAX_REDIRECTS: u32 = 10;

/// The maximum time between two reads.
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// The maximum time to connect to a server.
///
/// This value is set lower to fail relatively quickly when the index is unreachable or down.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Total duration an upload may take.
///
/// reqwest does not support something like a read timeout for uploads, so we have to set a (large)
/// timeout on the entire upload.
pub const DEFAULT_READ_TIMEOUT_UPLOAD: Duration = Duration::from_mins(15);

/// Returns the HTTP/2 keep-alive PING acknowledgement timeout for a client read timeout.
///
/// Scaling with the read timeout gives slow peers longer to acknowledge a PING, while the upper
/// bound detects a dead connection promptly even with the longer timeout used for uploads.
fn ping_ack_timeout(read_timeout: Duration) -> Duration {
    (read_timeout / 3).clamp(Duration::from_secs(10), Duration::from_secs(20))
}

#[derive(Debug, Error)]
pub enum ClientBuildError {
    #[error("failed to build HTTP client")]
    Reqwest(#[source] uv_reqwest::Error),
    #[error("failed to build HTTP client")]
    SystemCertificates(#[source] NoSystemCertificates),
    #[error(transparent)]
    Credentials(#[from] CredentialsFromUrlError),
    #[error(transparent)]
    IndexCredentials(#[from] IndexCredentialsError),
}

impl ClientBuildError {
    /// Return whether this is an expected user-facing failure.
    pub fn is_user_failure(&self) -> bool {
        match self {
            Self::SystemCertificates(_) | Self::Credentials(_) | Self::IndexCredentials(_) => true,
            Self::Reqwest(_) => false,
        }
    }
}

impl From<uv_reqwest::Error> for ClientBuildError {
    fn from(error: uv_reqwest::Error) -> Self {
        // The platform verifier reports an empty system root store as a general rustls error.
        if error.is_builder()
            && Chain::new(&error).any(|cause| {
                matches!(
                    cause.downcast_ref::<rustls::Error>(),
                    Some(rustls::Error::General(message))
                        if message == "No CA certificates were loaded from the system"
                )
            })
        {
            Self::SystemCertificates(NoSystemCertificates(error))
        } else {
            Self::Reqwest(error)
        }
    }
}

/// The platform verifier could not load usable system CA roots.
#[derive(Debug, Error)]
#[error(transparent)]
pub struct NoSystemCertificates(uv_reqwest::Error);

impl Hinted for NoSystemCertificates {
    fn hints(&self) -> Hints<'_> {
        if env::var_os(EnvVars::SSL_CERT_FILE).is_some_and(|path| path.is_empty()) {
            return Hints::from(
                "`SSL_CERT_FILE` is set to an empty value. Unset it to allow uv to read the system CA store.",
            );
        }

        let distro = LinuxOsRelease::from_env().and_then(|release| release.id);
        let install_hint = match distro {
            Some(LinuxDistributionId::Alpine) => {
                "To install a system CA bundle, run `apk add --no-cache ca-certificates`."
            }
            Some(LinuxDistributionId::Debian | LinuxDistributionId::Ubuntu) => {
                "To install a system CA bundle, run `apt-get update && apt-get install -y ca-certificates`."
            }
            Some(
                LinuxDistributionId::Fedora
                | LinuxDistributionId::Rocky
                | LinuxDistributionId::AlmaLinux,
            ) => "To install a system CA bundle, run `dnf install -y ca-certificates`.",
            Some(LinuxDistributionId::Other(_)) | None => {
                "Install or repair the system CA store in the environment running uv."
            }
        };
        Hints::from(format!(
            "{install_hint} To use bundled Mozilla roots instead, use `--tls-ca-store bundled`."
        ))
    }
}

/// Selectively skip parts or the entire auth middleware.
#[derive(Debug, Clone, Copy, Default)]
pub enum AuthIntegration {
    /// Run the full auth middleware, including sending an unauthenticated request first.
    #[default]
    Default,
    /// Send only an authenticated request without cloning and sending an unauthenticated request
    /// first. Errors if no credentials were found.
    OnlyAuthenticated,
    /// Skip the auth middleware entirely. The caller is responsible for managing authentication.
    NoAuthMiddleware,
}

/// A builder for an [`BaseClient`].
#[derive(Debug, Clone)]
pub struct BaseClientBuilder<'a> {
    keyring: KeyringProviderType,
    preview: Preview,
    allow_insecure_host: Vec<TrustedHost>,
    tls_ca_stores: TlsCaStores,
    custom_certificates: Option<Certificates>,
    retries: u32,
    connectivity: Connectivity,
    markers: Option<&'a MarkerEnvironment>,
    platform: Option<&'a Platform>,
    auth_integration: AuthIntegration,
    credentials_prompt: Option<CredentialsPrompt>,
    /// Global authentication cache for a uv invocation to share credentials across uv clients.
    credentials_cache: Arc<CredentialsCache>,
    indexes: Indexes,
    read_timeout: Duration,
    connect_timeout: Duration,
    metadata_range_request: MetadataRangeRequest,
    extra_middleware: Option<ExtraMiddleware>,
    proxies: Vec<Proxy>,
    http_proxy: Option<ProxyUrl>,
    https_proxy: Option<ProxyUrl>,
    no_proxy: Option<Vec<String>>,
    redirect_policy: RedirectPolicy,
    /// Optional custom reqwest client to use instead of creating a new one.
    custom_client: Option<Client>,
    /// uv subcommand in which this client is being used
    subcommand: Option<Vec<String>>,
    /// Optional name for this client, used in debug logging.
    client_name: Option<&'static str>,
    /// Whether to disable retry delays (for testing).
    no_retry_delay: bool,
    /// A shared, dedicated blocking pool for short-lived cache reads.
    cache_read_runtime: Arc<CacheReadRuntime>,
}

#[derive(Debug)]
struct CacheReadRuntime {
    workers: usize,
    runtime: OnceLock<tokio::runtime::Runtime>,
}

impl CacheReadRuntime {
    fn new(workers: usize) -> Self {
        Self {
            workers,
            runtime: OnceLock::new(),
        }
    }

    fn get(&self) -> &tokio::runtime::Runtime {
        self.runtime.get_or_init(|| {
            tokio::runtime::Builder::new_current_thread()
                .thread_name("uv-cache-read")
                .thread_stack_size(min_stack_size())
                .max_blocking_threads(self.workers)
                .build()
                .expect("Failed building the cache-read Runtime")
        })
    }
}

impl Drop for CacheReadRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            // This pool can be released from within uv's main runtime, where waiting for another
            // runtime to shut down is not permitted.
            runtime.shutdown_background();
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
enum RedirectPolicy {
    /// Authenticate and retry the requested URL.
    #[default]
    Standard,
    /// Authenticate and retry each destination in the chain independently.
    Registry,
    /// Return redirects to the caller.
    Manual,
}

/// A list of user-defined middlewares to be applied to the client.
#[derive(Clone)]
pub struct ExtraMiddleware(pub Vec<Arc<dyn Middleware>>);

impl Debug for ExtraMiddleware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtraMiddleware")
            .field("0", &format!("{} middlewares", self.0.len()))
            .finish()
    }
}

impl Default for BaseClientBuilder<'_> {
    fn default() -> Self {
        Self {
            keyring: KeyringProviderType::default(),
            preview: Preview::default(),
            allow_insecure_host: vec![],
            tls_ca_stores: TlsCaStores::platform_default(Preview::default()),
            custom_certificates: None,
            connectivity: Connectivity::Online,
            retries: DEFAULT_RETRIES,
            markers: None,
            platform: None,
            auth_integration: AuthIntegration::default(),
            credentials_prompt: None,
            credentials_cache: Arc::new(CredentialsCache::default()),
            indexes: Indexes::new(),
            read_timeout: DEFAULT_READ_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            metadata_range_request: MetadataRangeRequest::default(),
            extra_middleware: None,
            proxies: vec![],
            http_proxy: None,
            https_proxy: None,
            no_proxy: None,
            redirect_policy: RedirectPolicy::default(),
            custom_client: None,
            subcommand: None,
            client_name: None,
            no_retry_delay: env::var_os(EnvVars::UV_INTERNAL__TEST_NO_HTTP_RETRY_DELAY).is_some(),
            cache_read_runtime: Arc::new(CacheReadRuntime::new(Concurrency::DEFAULT_CACHE_READS)),
        }
    }
}

impl<'a> BaseClientBuilder<'a> {
    pub fn new(
        connectivity: Connectivity,
        tls_ca_stores: TlsCaStores,
        allow_insecure_host: Vec<TrustedHost>,
        preview: Preview,
        read_timeout: Duration,
        connect_timeout: Duration,
        retries: u32,
    ) -> Self {
        Self {
            preview,
            allow_insecure_host,
            tls_ca_stores,
            retries,
            connectivity,
            read_timeout,
            connect_timeout,
            ..Self::default()
        }
    }

    /// Return the preview features enabled for this client.
    pub(crate) fn preview(&self) -> Preview {
        self.preview
    }

    /// Use the supplied transport and its TLS configuration for every destination.
    /// uv still applies its connectivity, authentication, retry and redirect middleware.
    #[must_use]
    pub fn custom_client(mut self, client: Client) -> Self {
        self.custom_client = Some(client);
        self
    }

    #[must_use]
    pub fn keyring(mut self, keyring_type: KeyringProviderType) -> Self {
        self.keyring = keyring_type;
        self
    }

    #[must_use]
    pub fn allow_insecure_host(mut self, allow_insecure_host: Vec<TrustedHost>) -> Self {
        self.allow_insecure_host = allow_insecure_host;
        self
    }

    #[must_use]
    pub fn connectivity(mut self, connectivity: Connectivity) -> Self {
        self.connectivity = connectivity;
        self
    }

    #[must_use]
    pub fn retries(mut self, retries: u32) -> Self {
        self.retries = retries;
        self
    }

    #[must_use]
    pub fn no_retry_delay(mut self, no_retry_delay: bool) -> Self {
        self.no_retry_delay = no_retry_delay;
        self
    }

    /// Require wheel metadata to be fetched with HTTP range requests when separate metadata is
    /// unavailable.
    #[must_use]
    pub fn metadata_range_request(mut self, request: MetadataRangeRequest) -> Self {
        self.metadata_range_request = request;
        self
    }

    pub(crate) fn configured_metadata_range_request(&self) -> MetadataRangeRequest {
        self.metadata_range_request
    }

    /// Set the number of workers available for reading cached HTTP responses.
    #[must_use]
    pub fn cache_read_concurrency(mut self, workers: usize) -> Self {
        self.cache_read_runtime = Arc::new(CacheReadRuntime::new(workers));
        self
    }

    #[must_use]
    pub fn with_tls_ca_stores(mut self, stores: TlsCaStores) -> Self {
        self.tls_ca_stores = stores;
        self
    }

    /// Use custom certificate authorities for TLS verification.
    #[must_use]
    pub fn custom_certificates(mut self, certificates: Certificates) -> Self {
        self.custom_certificates = Some(certificates);
        self
    }

    #[must_use]
    pub(crate) fn markers(mut self, markers: &'a MarkerEnvironment) -> Self {
        self.markers = Some(markers);
        self
    }

    #[must_use]
    pub(crate) fn platform(mut self, platform: &'a Platform) -> Self {
        self.platform = Some(platform);
        self
    }

    #[must_use]
    pub fn auth_integration(mut self, auth_integration: AuthIntegration) -> Self {
        self.auth_integration = auth_integration;
        self
    }

    /// Configure a fallback prompt for requests that require authentication.
    #[must_use]
    pub fn credentials_prompt(mut self, prompt: CredentialsPrompt) -> Self {
        self.credentials_prompt = Some(prompt);
        self
    }

    #[must_use]
    pub(crate) fn indexes(mut self, indexes: Indexes) -> Self {
        self.indexes = indexes;
        self
    }

    #[must_use]
    pub fn read_timeout(mut self, read_timeout: Duration) -> Self {
        self.read_timeout = read_timeout;
        self
    }

    #[must_use]
    pub fn connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.connect_timeout = connect_timeout;
        self
    }

    #[must_use]
    pub fn extra_middleware(mut self, middleware: ExtraMiddleware) -> Self {
        self.extra_middleware = Some(middleware);
        self
    }

    #[must_use]
    pub fn proxy(mut self, proxy: Proxy) -> Self {
        self.proxies.push(proxy);
        self
    }

    #[must_use]
    pub fn http_proxy(mut self, http_proxy: Option<ProxyUrl>) -> Self {
        self.http_proxy = http_proxy;
        self
    }

    #[must_use]
    pub fn https_proxy(mut self, https_proxy: Option<ProxyUrl>) -> Self {
        self.https_proxy = https_proxy;
        self
    }

    #[must_use]
    pub fn no_proxy(mut self, no_proxy: Option<Vec<String>>) -> Self {
        self.no_proxy = no_proxy;
        self
    }

    /// Return redirect responses to the caller.
    #[must_use]
    pub fn no_redirect(mut self) -> Self {
        self.redirect_policy = RedirectPolicy::Manual;
        self
    }

    #[must_use]
    pub(crate) fn registry_redirects(mut self) -> Self {
        self.redirect_policy = RedirectPolicy::Registry;
        self
    }

    #[must_use]
    pub fn subcommand(mut self, subcommand: Vec<String>) -> Self {
        self.subcommand = Some(subcommand);
        self
    }

    #[must_use]
    pub fn client_name(mut self, name: &'static str) -> Self {
        self.client_name = Some(name);
        self
    }

    pub fn credentials_cache(&self) -> &CredentialsCache {
        &self.credentials_cache
    }

    /// See [`CredentialsCache::store_credentials_from_url`].
    pub fn store_credentials_from_url(
        &self,
        url: &SafeUrl,
    ) -> Result<bool, CredentialsFromUrlError> {
        self.credentials_cache.store_credentials_from_url(url)
    }

    /// See [`CredentialsCache::store_credentials`].
    pub fn store_credentials(&self, url: &SafeUrl, credentials: Credentials) {
        self.credentials_cache.store_credentials(url, credentials);
    }

    pub fn is_offline(&self) -> bool {
        matches!(self.connectivity, Connectivity::Offline)
    }

    /// Create a [`RetryPolicy`] for the client.
    pub fn retry_policy(&self) -> ExponentialBackoff {
        retry_policy(self.retries, self.no_retry_delay)
    }

    pub fn build(&self) -> Result<BaseClient, ClientBuildError> {
        if let Some(name) = self.client_name {
            debug!(
                "Using request connect timeout of {}s and read timeout of {}s for {} client",
                self.connect_timeout.as_secs(),
                self.read_timeout.as_secs(),
                name
            );
        } else {
            debug!(
                "Using request connect timeout of {}s and read timeout of {}s",
                self.connect_timeout.as_secs(),
                self.read_timeout.as_secs()
            );
        }

        // Use the custom client if provided, otherwise create a new one
        let (raw_client, raw_dangerous_client, certificate_source) = match &self.custom_client {
            Some(client) => (client.clone(), client.clone(), CertificateSource::Unknown),
            None => {
                self.create_secure_and_insecure_clients(self.read_timeout, self.connect_timeout)?
            }
        };

        Ok(self.wrap(
            raw_client,
            raw_dangerous_client,
            certificate_source,
            self.read_timeout,
        ))
    }

    /// Share connection pools between clients with different middleware configurations.
    pub(crate) fn wrap_existing(&self, existing: &BaseClient) -> BaseClient {
        self.wrap(
            existing.transport.secure.clone(),
            existing.transport.insecure.clone(),
            existing.certificate_source,
            existing.read_timeout,
        )
    }

    fn wrap(
        &self,
        secure: Client,
        insecure: Client,
        certificate_source: CertificateSource,
        read_timeout: Duration,
    ) -> BaseClient {
        let transport = Arc::new(Transport {
            secure,
            insecure,
            allow_insecure_host: self.allow_insecure_host.clone(),
        });
        let client = self.middleware_client(&transport);
        BaseClient {
            client,
            transport,
            connectivity: self.connectivity,
            retries: self.retries,
            no_retry_delay: self.no_retry_delay,
            read_timeout,
            credentials_cache: self.credentials_cache.clone(),
            certificate_source,
            cache_read_runtime: self.cache_read_runtime.clone(),
        }
    }

    fn create_secure_and_insecure_clients(
        &self,
        read_timeout: Duration,
        connect_timeout: Duration,
    ) -> Result<(Client, Client, CertificateSource), ClientBuildError> {
        // Create user agent.
        let mut user_agent_string = format!("uv/{}", version());

        // Add linehaul metadata.
        let linehaul = LineHaul::new(self.markers, self.platform, self.subcommand.clone());
        if let Ok(output) = serde_json::to_string(&linehaul) {
            let _ = write!(user_agent_string, " {output}");
        }

        let (certificate_source, custom_certs) = if let Some(custom) = &self.custom_certificates {
            (CertificateSource::Custom, Some(custom.to_reqwest_certs()))
        } else if self.is_offline() {
            // An empty override lets offline clients read the cache without loading a CA store.
            (CertificateSource::Offline, Some(Vec::new()))
        } else {
            (CertificateSource::Stores(self.tls_ca_stores), None)
        };

        // Create a secure client that validates certificates.
        let raw_client = self.create_client(
            &user_agent_string,
            read_timeout,
            connect_timeout,
            custom_certs.clone(),
            Security::Secure,
        )?;

        // Create an insecure client that accepts invalid certificates.
        let raw_dangerous_client = self.create_client(
            &user_agent_string,
            read_timeout,
            connect_timeout,
            custom_certs,
            Security::Insecure,
        )?;

        Ok((raw_client, raw_dangerous_client, certificate_source))
    }

    fn create_client(
        &self,
        user_agent: &str,
        read_timeout: Duration,
        connect_timeout: Duration,
        custom_certs: Option<Vec<Certificate>>,
        security: Security,
    ) -> Result<Client, ClientBuildError> {
        // Configure the builder.
        let client_builder = ClientBuilder::new()
            .http1_title_case_headers()
            .user_agent(user_agent)
            // An index or artifact URL can contain a signature in the query string.
            .referer(false)
            .pool_max_idle_per_host(20)
            .read_timeout(read_timeout)
            .connect_timeout(connect_timeout);

        let client_builder = if self.preview.is_enabled(PreviewFeature::Http2KeepAlive) {
            client_builder
                .http2_keep_alive_interval(Duration::from_secs(15))
                .http2_keep_alive_timeout(ping_ack_timeout(read_timeout))
        } else {
            client_builder
        };

        // If necessary, accept invalid certificates.
        let client_builder = match security {
            Security::Secure => client_builder,
            Security::Insecure => client_builder.tls_danger_accept_invalid_origin_certs(true),
        };

        // Workspace tests can enable every client feature. Keep uv on the system
        // resolver with its configured codecs and TLS backend in those builds too.
        let client_builder = client_builder
            .no_hickory_dns()
            .no_brotli()
            .tls_backend_rustls();

        // Configure the certificate source.
        //
        // Non-empty `SSL_CERT_FILE` and `SSL_CERT_DIR` values override the default certificate
        // source, even when no valid certificates can be loaded from their configured paths.
        let client_builder =
            if let Some(custom_certs) = custom_certs {
                client_builder.tls_certs_only(custom_certs)
            } else {
                match self.tls_ca_stores {
                    TlsCaStores::System => client_builder,
                    TlsCaStores::Bundled => client_builder
                        .tls_certs_only(Certificates::webpki_roots().to_reqwest_certs()),
                    TlsCaStores::SystemAndBundled => client_builder
                        .tls_certs_merge(Certificates::webpki_roots().to_reqwest_certs()),
                }
            };

        // Configure mTLS.
        let client_builder = if let Some(ssl_client_cert) = env::var_os(EnvVars::SSL_CLIENT_CERT) {
            match read_identity(&ssl_client_cert) {
                Ok(identity) => client_builder.identity(identity),
                Err(err) => {
                    warn_user_once_with_chain!(
                        anyhow::Error::from(err)
                            .context("Ignoring invalid `SSL_CLIENT_CERT`")
                            .as_ref()
                    );
                    client_builder
                }
            }
        } else {
            client_builder
        };

        // apply proxies
        let mut client_builder = client_builder;
        for p in &self.proxies {
            client_builder = client_builder.proxy(p.clone());
        }

        let no_proxy = self
            .no_proxy
            .as_ref()
            .and_then(|no_proxy| NoProxy::from_string(&no_proxy.join(",")));

        if let Some(http_proxy) = &self.http_proxy {
            let proxy = http_proxy
                .as_proxy(ProxyUrlKind::Http)?
                .no_proxy(no_proxy.clone());
            client_builder = client_builder.proxy(proxy);
        }

        if let Some(https_proxy) = &self.https_proxy {
            let proxy = https_proxy
                .as_proxy(ProxyUrlKind::Https)?
                .no_proxy(no_proxy);
            client_builder = client_builder.proxy(proxy);
        }

        client_builder.build().map_err(Into::into)
    }

    pub(crate) fn wrap_without_redirects(self, existing: &BaseClient) -> ClientWithMiddleware {
        self.no_redirect().middleware_client(&existing.transport)
    }

    fn middleware_client(&self, transport: &Arc<Transport>) -> ClientWithMiddleware {
        let builder = uv_reqwest_middleware::ClientBuilder::new(transport.secure.clone());
        match self.connectivity {
            Connectivity::Offline => builder.with(OfflineMiddleware),
            Connectivity::Online => {
                let retries = (self.retries > 0).then(|| self.retry_policy());
                let redirects = |retries| FollowRedirects {
                    client: transport.secure.clone(),
                    policy: self.redirect_policy,
                    indexes: matches!(self.redirect_policy, RedirectPolicy::Registry)
                        .then(|| self.indexes.clone()),
                    retries,
                };
                let builder = match self.redirect_policy {
                    RedirectPolicy::Registry => {
                        self.apply_middleware(builder.with(redirects(retries)))
                    }
                    RedirectPolicy::Standard | RedirectPolicy::Manual => {
                        let builder = match retries {
                            Some(policy) => builder.with(UvRetryMiddleware(policy)),
                            None => builder,
                        };
                        self.apply_middleware(builder).with(redirects(None))
                    }
                };
                builder.with_arc(transport.clone())
            }
        }
        .build()
    }

    fn apply_middleware(
        &self,
        mut client: uv_reqwest_middleware::ClientBuilder,
    ) -> uv_reqwest_middleware::ClientBuilder {
        // When supplied, add the extra middleware.
        if let Some(extra_middleware) = &self.extra_middleware {
            for middleware in &extra_middleware.0 {
                client = client.with_arc(middleware.clone());
            }
        }

        client = client.with(AzureStorageMiddleware {
            preview: self.preview,
        });

        // Initialize the authentication middleware to set headers.
        match self.auth_integration {
            AuthIntegration::Default | AuthIntegration::OnlyAuthenticated => {
                let auth_middleware = AuthMiddleware::new()
                    .with_cache_arc(self.credentials_cache.clone())
                    .with_indexes(self.indexes.clone())
                    .with_keyring(self.keyring.to_provider())
                    .with_credentials_prompt(self.credentials_prompt.clone())
                    .with_preview(self.preview)
                    .with_only_authenticated(matches!(
                        self.auth_integration,
                        AuthIntegration::OnlyAuthenticated
                    ));
                client = client.with(auth_middleware);
            }
            AuthIntegration::NoAuthMiddleware => {
                // The downstream code uses custom auth logic.
            }
        }

        // Check responses before the auth middleware caches credentials.
        client.with(StatusCodeMiddleware)
    }
}

/// A base client for HTTP requests.
#[derive(Debug, Clone)]
pub struct BaseClient {
    client: ClientWithMiddleware,
    transport: Arc<Transport>,
    /// The connectivity mode to use.
    connectivity: Connectivity,
    /// Configured client read timeout.
    read_timeout: Duration,
    /// The number of retries to attempt on transient errors.
    retries: u32,
    /// Whether to disable retry delays (for testing).
    no_retry_delay: bool,
    /// Global authentication cache for a uv invocation to share credentials across uv clients.
    credentials_cache: Arc<CredentialsCache>,
    /// The certificate roots used by the underlying HTTP client.
    certificate_source: CertificateSource,
    /// A shared, dedicated blocking pool for short-lived cache reads.
    cache_read_runtime: Arc<CacheReadRuntime>,
}

/// The CA stores to trust when no custom certificates are configured.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum TlsCaStores {
    System,
    Bundled,
    SystemAndBundled,
}

impl TlsCaStores {
    /// Choose the default store when the user has not selected one.
    pub fn platform_default(preview: Preview) -> Self {
        if cfg!(any(target_os = "macos", windows))
            || (cfg!(target_os = "linux") && preview.is_enabled(PreviewFeature::SystemCertsDefault))
        {
            Self::System
        } else {
            Self::Bundled
        }
    }

    /// The `system-certs` setting selects exactly one store.
    pub const fn from_system_certs(system_certs: bool) -> Self {
        if system_certs {
            Self::System
        } else {
            Self::Bundled
        }
    }
}

/// The certificate roots used by a [`BaseClient`].
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum CertificateSource {
    Stores(TlsCaStores),
    /// Offline clients do not load a CA store.
    Offline,
    /// Custom certificate roots.
    Custom,
    /// An externally constructed client whose certificate roots are unknown.
    Unknown,
}

#[derive(Debug, Clone, Copy)]
enum Security {
    /// The client should use secure settings, i.e., valid certificates.
    Secure,
    /// The client should use insecure settings, i.e., skip certificate validation.
    Insecure,
}

impl BaseClient {
    pub(crate) fn cache_read_runtime(&self) -> &tokio::runtime::Runtime {
        self.cache_read_runtime.get()
    }

    /// The client to pass to libraries that accept a [`ClientWithMiddleware`].
    pub fn middleware_client(&self) -> &ClientWithMiddleware {
        &self.client
    }

    pub fn get<P: SerializationPolicy>(&self, url: SafeUrl<P>) -> RequestBuilder {
        self.client.get(url.into_unsafe_url())
    }

    pub fn post<P: SerializationPolicy>(&self, url: SafeUrl<P>) -> RequestBuilder {
        self.client.post(url.into_unsafe_url())
    }

    pub(crate) fn head<P: SerializationPolicy>(&self, url: SafeUrl<P>) -> RequestBuilder {
        self.client.head(url.into_unsafe_url())
    }

    /// Return the [`GitHttpSettings`] for fetching from the given URL.
    pub fn git_http_settings(&self, url: &SafeUrl) -> GitHttpSettings {
        GitHttpSettings::default()
            .with_disabled_ssl(self.transport.disable_ssl(url))
            .with_offline(self.connectivity().is_offline())
    }

    /// The configured client read timeout.
    pub(crate) fn read_timeout(&self) -> Duration {
        self.read_timeout
    }

    /// The configured connectivity mode.
    pub fn connectivity(&self) -> Connectivity {
        self.connectivity
    }

    /// The [`RetryPolicy`] for the client.
    pub fn retry_policy(&self) -> ExponentialBackoff {
        retry_policy(self.retries, self.no_retry_delay)
    }

    pub(crate) fn credentials_cache(&self) -> &Arc<CredentialsCache> {
        &self.credentials_cache
    }

    pub(crate) fn certificate_source(&self) -> CertificateSource {
        self.certificate_source
    }

    /// The reqwest client without middleware.
    ///
    /// For libraries that require a [`uv_reqwest::Client`]. uv's offline mode, authentication,
    /// application retries and per-host TLS exceptions require [`Self::middleware_client`].
    pub fn raw_client(&self) -> &Client {
        &self.transport.secure
    }
}

struct FollowRedirects {
    indexes: Option<Indexes>,
    client: Client,
    policy: RedirectPolicy,
    retries: Option<ExponentialBackoff>,
}

#[async_trait::async_trait]
impl Middleware for FollowRedirects {
    async fn handle(
        &self,
        request: Request,
        extensions: &mut Extensions,
        next: Next<'_>,
    ) -> uv_reqwest_middleware::Result<Response> {
        let execution = self.client.execution(request);
        let execution = match self.policy {
            RedirectPolicy::Standard => execution,
            RedirectPolicy::Registry => execution
                .redirect(uv_reqwest::redirect::Policy::registry())
                .transport_read_timeout_only(),
            RedirectPolicy::Manual => execution.redirect(uv_reqwest::redirect::Policy::none()),
        };
        let mut sender = MiddlewareSender {
            next,
            retries: self
                .retries
                .map(|policy| RetryBudget::for_request(policy, extensions)),
            first: Some(extensions),
            session: self.indexes.as_ref().map(IndexSession::new),
        };
        let result = execution.send(&mut sender).await;
        match sender.retries {
            Some(budget) => budget.finish(result),
            None => result,
        }
    }
}

struct MiddlewareSender<'a> {
    session: Option<IndexSession<'a>>,
    next: Next<'a>,
    first: Option<&'a mut Extensions>,
    retries: Option<RetryBudget>,
}

impl uv_reqwest::HopSender for MiddlewareSender<'_> {
    type Error = uv_reqwest_middleware::Error;

    fn shares_credential_scope(&self, redirect: uv_reqwest::redirect::Redirect<'_>) -> bool {
        self.session.as_ref().is_none_or(|session| {
            session.shares_credential_scope(
                SafeUrl::ref_cast(redirect.from),
                SafeUrl::ref_cast(redirect.to),
            )
        })
    }

    async fn send(&mut self, request: Request) -> Result<Response, Self::Error> {
        // Only the first destination sees caller extensions or returns updates.
        // A redirect gets fresh extension state and shares the chain's retry budget.
        let mut fresh = Extensions::new();
        let extensions = self.first.take().unwrap_or(&mut fresh);
        let _hop = self
            .session
            .as_mut()
            .and_then(|session| session.prepare(&request, extensions));
        let next = self.next.clone();
        match &mut self.retries {
            Some(budget) => budget.send(request, extensions, next).await,
            None => next.run(request, extensions).await,
        }
    }
}

#[derive(Debug)]
struct Transport {
    secure: Client,
    insecure: Client,
    allow_insecure_host: Vec<TrustedHost>,
}

impl Transport {
    fn disable_ssl(&self, url: &SafeUrl) -> bool {
        self.allow_insecure_host
            .iter()
            .any(|host| host.matches(url))
    }
}

#[async_trait::async_trait]
impl Middleware for Transport {
    async fn handle(
        &self,
        request: Request,
        _extensions: &mut Extensions,
        _next: Next<'_>,
    ) -> uv_reqwest_middleware::Result<Response> {
        let client = if self.disable_ssl(SafeUrl::ref_cast(request.url())) {
            &self.insecure
        } else {
            &self.secure
        };
        let listing = AuthenticatedListing::for_request(&request);
        let mut response = client.execute(request).await?;
        if let Some(listing) = listing {
            listing.attach(&mut response);
        }
        Ok(response)
    }
}

/// Create a [`RetryPolicy`] with the given number of retries.
fn retry_policy(retries: u32, no_retry_delay: bool) -> ExponentialBackoff {
    let mut builder = ExponentialBackoff::builder();
    if no_retry_delay {
        builder = builder.retry_bounds(Duration::from_millis(0), Duration::from_millis(0));
    } else {
        // Configure an effective minimum between attempts of 1s and a real maximum of 30s.
        builder = builder
            .jitter(Jitter::Bounded)
            .retry_bounds(Duration::from_secs(2), Duration::from_secs(30));
    }
    builder.build_with_max_retries(retries)
}

/// Try a fallible async operation against each URL in order, with exponential backoff.
///
/// URLs are tried in sequence without any backoff between them. Backoff is only applied after all
/// URLs have been exhausted. On the next retry attempt the full URL list is tried again from the
/// beginning.
pub async fn fetch_with_url_fallback<T, E, F>(
    urls: &[SafeUrl],
    retry_policy: ExponentialBackoff,
    subject: &str,
    mut attempt: F,
) -> Result<T, E>
where
    F: AsyncFnMut(SafeUrl) -> Result<T, E>,
    E: RetriableError + From<SystemTimeError>,
{
    let mut retry_state = RetryState::start(
        retry_policy,
        // The last URL will trigger backoff if it fails.
        urls.last().expect("urls must not be empty").clone(),
    );

    'retry: loop {
        for (i, url) in urls.iter().enumerate() {
            let is_last = i == urls.len() - 1;
            match attempt(url.clone()).await {
                Ok(result) => return Ok(result),
                Err(err) => {
                    if !is_last && err.should_try_next_url() {
                        warn!(
                            "Failed to fetch {subject} from `{url}` ({err}); falling back to `{}`",
                            urls[i + 1]
                        );
                        continue;
                    }
                    // All URLs exhausted; apply the retry policy.
                    if let Some(backoff) = retry_state.should_retry(&err, err.retries()) {
                        retry_state.sleep_backoff(backoff).await;
                        continue 'retry;
                    }
                    return if retry_state.total_retries() > 0 {
                        let retries = retry_state.total_retries();
                        Err(err.into_retried(retries, retry_state.duration()?))
                    } else {
                        Err(err)
                    };
                }
            }
        }
        unreachable!("urls must not be empty");
    }
}

// TODO(konsti): Remove once we find a native home for `retries_from_env`
#[derive(Debug, Error)]
pub enum RetryParsingError {
    #[error("Failed to parse `UV_HTTP_RETRIES`")]
    ParseInt(#[from] ParseIntError),
}

#[cfg(test)]
mod tests {
    use super::*;

    use test_case::test_case;

    #[test_case(5, 10)]
    #[test_case(30, 10)]
    #[test_case(45, 15)]
    #[test_case(60, 20)]
    #[test_case(900, 20)]
    fn ping_ack_timeout_scales_with_read_timeout(read_timeout: u64, expected: u64) {
        assert_eq!(
            ping_ack_timeout(Duration::from_secs(read_timeout)),
            Duration::from_secs(expected),
            "read timeout of {read_timeout} seconds"
        );
    }

    #[tokio::test]
    async fn cache_read_runtime_can_be_dropped_from_an_async_context() {
        let runtime = CacheReadRuntime::new(1);
        runtime.get().spawn_blocking(|| {}).await.unwrap();
        drop(runtime);
    }
}
