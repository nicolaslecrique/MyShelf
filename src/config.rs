use figment::{
    Figment,
    providers::{Env, Format, Toml},
};
use serde::Deserialize;
use url::Url;

/// Server configuration, loaded with figment from (lowest to highest priority):
/// 1. built-in defaults (the `#[serde(default = ...)]` functions below, suited
///    to local dev); `auth` and `database` have none and must be set,
/// 2. the optional TOML file `myshelf.toml` for local overrides (git-ignored,
///    see `myshelf.example.toml`; path overridable with `MYSHELF_CONFIG`;
///    a missing file is fine),
/// 3. environment variables prefixed `MYSHELF_` (e.g. `MYSHELF_LISTEN_ADDRESS`),
///    which is how deployments configure the server. `__` separates nested keys:
///    `MYSHELF_AUTH__ISSUER` sets `auth.issuer`.
///
/// No `Debug`: it would print the database password (in `database.url`).
#[derive(Deserialize)]
pub struct Config {
    /// `host:port` the HTTP server binds to.
    #[serde(default = "Config::default_listen_address")]
    pub listen_address: String,
    /// Host names accepted in the HTTP `Host` header (DNS-rebinding protection).
    /// Behind a platform like Scaleway this must include the public hostname,
    /// otherwise every request is rejected. Env var form: a JSON list, e.g.
    /// `MYSHELF_ALLOWED_HOSTS='["my-app.functions.fnc.fr-par.scw.cloud"]'`.
    /// An empty list (`'[]'`) accepts any host: use it only behind a gateway
    /// that already routes by hostname (the Scaleway deployment does).
    #[serde(default = "Config::default_allowed_hosts")]
    pub allowed_hosts: Vec<String>,
    /// Which logs to keep: a default level plus optional
    /// per-crate levels, e.g. `info` or `debug,rmcp=warn`.
    #[serde(default = "Config::default_log_filter")]
    pub log_filter: String,
    /// Login for the `/mcp` endpoint. Required: the server doesn't start
    /// without it, so `/mcp` is never exposed unauthenticated by mistake.
    pub auth: AuthConfig,
    /// The PostgreSQL database. Required, like `auth` (and declared after it,
    /// so that a config missing both reports `auth` first).
    pub database: DatabaseConfig,
}

/// The PostgreSQL database `MyShelf` stores its data in.
#[derive(Deserialize)]
pub struct DatabaseConfig {
    /// Connection URL, `postgres://user:password@host:port/dbname`, with
    /// `?sslmode=verify-full` for a database outside the machine. A secret: it
    /// holds the password.
    pub url: String,
    /// Maximum number of open connections. A Serverless SQL Database caps
    /// connections by its size, and each instance of the app opens its own.
    #[serde(default = "DatabaseConfig::default_max_connections")]
    pub max_connections: u32,
    /// Seconds a request waits for a connection before failing. It includes
    /// waking up an idle Serverless SQL Database, which takes a few seconds.
    #[serde(default = "DatabaseConfig::default_acquire_timeout_secs")]
    pub acquire_timeout_secs: u64,
}

impl DatabaseConfig {
    fn default_max_connections() -> u32 {
        5
    }

    fn default_acquire_timeout_secs() -> u64 {
        30
    }
}

/// The `OAuth` / `OpenID Connect` provider users log in with (`WorkOS` `AuthKit`,
/// Keycloak, Logto...). `MyShelf` only checks the access tokens it issues, so
/// nothing here is specific to one provider.
///
/// `issuer` and `resource` are URLs but are kept as `String`: tokens must repeat
/// them character for character, and `Url` rewrites what it parses (it turns
/// `https://auth.example.com` into `https://auth.example.com/`).
#[derive(Debug, Deserialize)]
pub struct AuthConfig {
    /// The provider's issuer URL, exactly as in its tokens' `iss` claim (and its
    /// metadata's `issuer` field), e.g. `https://auth.example.com`.
    pub issuer: String,
    /// Where the provider publishes its public signing keys, as given in its
    /// docs or in its metadata's `jwks_uri` field, e.g.
    /// `https://<name>.authkit.app/oauth2/jwks` for `WorkOS` `AuthKit`.
    pub jwks_uri: Url,
    /// This server's public `/mcp` URL, e.g. `https://mcp.example.com/mcp`.
    /// Tokens must name it in their `aud` claim, so that a token issued for
    /// another app by the same provider is refused here.
    pub resource: String,
    /// Seconds after which the provider's signing keys are fetched again, so
    /// that a key it removed (rotated out, revoked) stops being accepted.
    #[serde(default = "AuthConfig::default_keys_max_age_secs")]
    pub keys_max_age_secs: u64,
    /// Minimum seconds between two fetches of the keys caused by tokens signed
    /// with an unknown key (anyone can send such tokens).
    #[serde(default = "AuthConfig::default_keys_min_refresh_interval_secs")]
    pub keys_min_refresh_interval_secs: u64,
    /// Timeout, in seconds, of each request to the provider.
    #[serde(default = "AuthConfig::default_http_timeout_secs")]
    pub http_timeout_secs: u64,
}

// These fill in whatever an `[auth]` section leaves out.
impl AuthConfig {
    fn default_keys_max_age_secs() -> u64 {
        3600
    }

    fn default_keys_min_refresh_interval_secs() -> u64 {
        30
    }

    fn default_http_timeout_secs() -> u64 {
        5
    }
}

impl Config {
    fn default_listen_address() -> String {
        "127.0.0.1:3000".to_string()
    }

    fn default_allowed_hosts() -> Vec<String> {
        ["localhost", "127.0.0.1", "::1"].map(String::from).to_vec()
    }

    fn default_log_filter() -> String {
        "info,rmcp=warn,sqlx=warn".to_string()
    }

    /// Loads the configuration from defaults, the TOML file and the environment.
    ///
    /// # Errors
    /// Returns an error if the file is malformed, a value has the wrong type,
    /// or a required value (`auth`, `database`) is missing.
    pub fn load() -> Result<Self, Box<figment::Error>> {
        let path = std::env::var("MYSHELF_CONFIG").unwrap_or_else(|_| "myshelf.toml".to_string());
        Figment::new()
            .merge(Toml::file(path))
            .merge(Env::prefixed("MYSHELF_").split("__"))
            .extract()
            .map_err(Box::new)
    }
}
