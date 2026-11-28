//! Shared setup for end-to-end tests: serves the app over real HTTP inside the
//! test process, connects an MCP client to it, and fakes an identity provider
//! for the login tests.
//!
//! WHY in the test process, not by running the `myshelf` binary: no process to
//! start, wait for and stop, and the config is passed as a value. Requests
//! still go through a real socket, exactly as from Claude. What only the
//! binary does (config loading, logs, signals) is tested in `binary.rs`.
//!
//! WHY `tests/common/mod.rs` and not `tests/common.rs`: Cargo compiles every
//! top-level file in `tests/` as its own test crate. A file inside a subdirectory is
//! not compiled on its own; test files pull it in with `mod common;`.
//!
//! Each test file compiles its own copy of this module and uses only part of it,
//! so unused-code warnings here are expected.
#![allow(dead_code)]

pub mod provider;
pub use provider::FakeProvider;

use myshelf::config::Config;
use rmcp::{
    // `ServiceExt` is a *trait* (a set of methods) that adds `.serve(transport)` to
    // MCP handlers. Calling it on a client handler performs the MCP handshake.
    ServiceExt,
    service::{RoleClient, RunningService},
    // The client side of the HTTP transport: it sends JSON-RPC messages to a URL
    // (this is the counterpart of `StreamableHttpService` in the server).
    transport::StreamableHttpClientTransport,
    transport::streamable_http_client::StreamableHttpClientTransportConfig,
};
use serde_json::json;

/// The client handle returned by [`TestServer::connect`].
pub type Client = RunningService<RoleClient, ()>;

/// The app, served on a free port in the background of the test's runtime. It
/// stops when the test ends (the runtime drops its background tasks).
pub struct TestServer {
    /// e.g. `http://127.0.0.1:41234`
    base_url: String,
}

impl TestServer {
    /// Starts the server with login through `provider`.
    pub async fn start(provider: &FakeProvider) -> Self {
        Self::with_issuer(&provider.issuer()).await
    }

    /// Starts the server with login through the provider at `issuer`.
    pub async fn with_issuer(issuer: &str) -> Self {
        // Port 0 = "any free port": tests run in parallel, and 3000 may be taken
        // by a server you're running in another terminal.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        // The same config a deployment would give, as JSON: settings left out
        // get their built-in defaults, and a developer's local `myshelf.toml`
        // is never read.
        let config: Config = serde_json::from_value(json!({
            "auth": { "issuer": issuer, "resource": format!("{base_url}/mcp") },
        }))
        .unwrap();
        let app = myshelf::app(&config).unwrap();
        // The socket is already listening, so requests sent before this task
        // runs just wait: no need to poll until the server is ready.
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { base_url }
    }

    /// The full URL of `path`, e.g. `url("/health")`.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    /// The `/mcp` URL, which is also the `resource` tokens must be issued for.
    pub fn resource(&self) -> String {
        self.url("/mcp")
    }

    /// GETs `path`.
    pub async fn get(&self, path: &str) -> reqwest::Response {
        reqwest::get(self.url(path)).await.unwrap()
    }

    /// Connects an MCP client to `/mcp`, logged in as `provider`'s test user.
    pub async fn connect(&self, provider: &FakeProvider) -> Client {
        let token = provider.sign(&provider.claims(&self.resource()));
        self.try_connect(Some(&token))
            .await
            .expect("MCP handshake failed")
    }

    /// Connects an MCP client to `/mcp`, sending `token` as a bearer token.
    pub async fn try_connect(&self, token: Option<&str>) -> Result<Client, String> {
        let mut config = StreamableHttpClientTransportConfig::with_uri(self.resource());
        if let Some(token) = token {
            config = config.auth_header(token);
        }
        let transport = StreamableHttpClientTransport::from_config(config);
        // `()` is the simplest possible client handler (it ignores server-initiated
        // requests, which we don't need). `.serve(transport)` performs the MCP
        // handshake (the `initialize` exchange).
        ().serve(transport).await.map_err(|e| e.to_string())
    }
}
