//! [`TestServer`]: the app served on a free port, with the test's database, and
//! MCP clients connected to it.

use crate::provider::FakeProvider;
use myshelf::config::Config;
use rmcp::model::CallToolResult;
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
use sqlx::{AssertSqlSafe, ConnectOptions, PgPool};

/// The URL of `db`'s database (the one `#[sqlx::test]` created for the test),
/// to configure the app with.
pub fn database_url(db: &PgPool) -> String {
    db.connect_options().to_url_lossy().to_string()
}

/// A free local address: bind port 0 (the OS picks a free port), then release
/// it. Nothing listens there until someone binds it again.
pub fn free_address() -> std::net::SocketAddr {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

/// The text of a tool result. A tool result is a list of content items (text,
/// image, ...): we take the first one and require it to be text (`as_text()`
/// returns `None` otherwise).
pub fn text(result: &CallToolResult) -> &str {
    &result.content[0].as_text().expect("text content").text
}

/// Runs `sql` in `db`, a query returning one number (e.g. `SELECT count(*) ...`).
pub async fn count(db: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

/// Deletes `db`'s database, closing the app's connections to it: an outage,
/// as far as the app can tell. Done from the server's `postgres` database, as
/// a database can't delete itself.
pub async fn delete_database(db: &PgPool) {
    let options = db.connect_options();
    let name = options.get_database().unwrap();
    let mut connection = options
        .as_ref()
        .clone()
        .database("postgres")
        .connect()
        .await
        .unwrap();
    // Names can't be query parameters; this one comes from sqlx.
    sqlx::query(AssertSqlSafe(format!(
        r#"DROP DATABASE "{name}" WITH (FORCE)"#
    )))
    .execute(&mut connection)
    .await
    .unwrap();
}

/// The client handle returned by [`TestServer::connect`].
pub type Client = RunningService<RoleClient, ()>;

/// The app, served on a free port in the background of the test's runtime. It
/// stops when this is dropped, at the end of the test.
pub struct TestServer {
    /// e.g. `http://127.0.0.1:41234`
    base_url: String,
    /// The background task serving the app.
    task: tokio::task::JoinHandle<()>,
}

/// Stops the app, which closes its connections to the test's database: sqlx
/// deletes the database right after the test, and that waits 5 s for open
/// connections, then fails (the database is then only deleted at the next run).
impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl TestServer {
    /// Starts the server with login through `provider`, storing in `db`.
    pub async fn start(provider: &FakeProvider, db: &PgPool) -> Self {
        Self::with_provider(&provider.issuer(), &provider.jwks_uri(), db).await
    }

    /// Starts the server with login through the provider `issuer`, whose keys
    /// are at `jwks_uri`, storing in `db`.
    pub async fn with_provider(issuer: &str, jwks_uri: &str, db: &PgPool) -> Self {
        // Port 0 = "any free port": tests run in parallel, and 3000 may be taken
        // by a server you're running in another terminal.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        // The same config a deployment would give, as JSON: settings left out
        // get their built-in defaults, and a developer's local `myshelf.toml`
        // is never read.
        let config: Config = serde_json::from_value(json!({
            "auth": {
                "issuer": issuer,
                "jwks_uri": jwks_uri,
                "resource": format!("{base_url}/mcp"),
            },
            "database": { "url": database_url(db) },
        }))
        .unwrap();
        let app = myshelf::app(&config).await.unwrap();
        // The socket is already listening, so requests sent before this task
        // runs just wait: no need to poll until the server is ready.
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { base_url, task }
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
        self.connect_as(provider, crate::provider::SUBJECT).await
    }

    /// Connects an MCP client to `/mcp`, logged in as `subject` at `provider`.
    pub async fn connect_as(&self, provider: &FakeProvider, subject: &str) -> Client {
        let token = provider.sign(&provider.claims_as(&self.resource(), subject));
        // The token is sent as a bearer token with every request.
        let config =
            StreamableHttpClientTransportConfig::with_uri(self.resource()).auth_header(token);
        let transport = StreamableHttpClientTransport::from_config(config);
        // `()` is the simplest possible client handler (it ignores server-initiated
        // requests, which we don't need). `.serve(transport)` performs the MCP
        // handshake (the `initialize` exchange).
        ().serve(transport).await.expect("MCP handshake failed")
    }
}
