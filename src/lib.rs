// BACKGROUND: MCP (Model Context Protocol) is a protocol that lets an AI client
// (e.g. Claude) discover and call "tools" exposed by a server. This crate is such
// a server. It serves MCP over HTTP at /mcp, for logged-in users only (see
// `auth.rs`).
//
// WHY a library (`lib.rs`) next to the binary (`main.rs`): Cargo builds them as
// two crates, and `main.rs` uses this one as `myshelf::...`. Tests can import a
// library but not a binary, so they build the app with `app()` and serve it
// inside the test process (see `tests/integration/main.rs`). `main.rs` keeps only
// what is specific to running as a program: config loading, logging, the
// listening socket and signals.

// `#![...]` (with the `!`) is an *inner attribute*: it applies to the whole crate.
// `allow(...)` silences a lint (a compiler/clippy warning). This project sets clippy
// `pedantic` to `deny` in Cargo.toml (warnings become errors), and the rmcp macros
// in `my_shelf.rs` generate `async` code with no `.await` inside, which would trip
// this lint. We can't edit generated code, so we silence the lint here.
#![allow(clippy::unused_async_trait_impl)]

// `Arc` = "atomically reference counted" pointer: lets several threads share
// ownership of the same value. Needed below because the session manager is shared
// between all incoming HTTP requests (handled concurrently on different threads).
use std::sync::Arc;

mod auth;
// `pub`: used by `main.rs` (and `config` by the tests too).
pub mod config;
mod db;
pub mod logging;
mod my_shelf;

use auth::{Auth, AuthSettings};
use config::{AuthConfig, Config};
use db::Db;
use my_shelf::MyShelf;

// `use` brings names into scope so we can write `tool` instead of `rmcp::tool`.
// The braces group several imports from the same crate (library).
use rmcp::transport::streamable_http_server::{
    // Config for the HTTP transport (allowed hosts, keep-alive, etc.).
    StreamableHttpServerConfig,
    // The actual HTTP service that speaks MCP. Plugs into axum (the web framework).
    StreamableHttpService,
    // We run stateless: no sessions are created or stored. Each request is
    // self-contained, so any instance can serve it (restarts, scale-to-zero and
    // multiple instances on Scaleway are all fine). `NeverSessionManager` is the
    // "no sessions" implementation.
    session::never::NeverSessionManager,
};

/// The whole HTTP application: every route, ready to be served.
///
/// Connects to the database and brings its schema up to date first, so a
/// server that can't reach its database doesn't start.
///
/// # Errors
/// Returns an error if the login configuration is invalid, or the database
/// can't be reached or migrated.
pub async fn app(config: &Config) -> Result<axum::Router, Box<dyn std::error::Error>> {
    let auth = Auth::new(auth_settings(&config.auth)).map_err(|e| format!("auth: {e}"))?;
    let db = Db::connect(&config.database)
        .await
        .map_err(|e| format!("database: {e}"))?;
    // `axum::Router` maps URL paths to handlers. `nest_service("/mcp", ...)` says:
    // "every request whose path starts with /mcp is handled by this MCP service".
    let mcp = axum::Router::new().nest_service("/mcp", mcp_service(config, db));
    Ok(axum::Router::new()
        // A liveness probe for the platform (e.g. Scaleway's health check).
        // It doesn't touch the database on purpose: probing it every 30 s
        // would keep an idle Serverless SQL Database awake, and billed.
        .route("/health", axum::routing::get(|| async { "ok" }))
        // `merge` adds another router's routes to this one. `protect` puts `/mcp`
        // behind login and adds the routes clients use to find how to log in.
        .merge(auth.protect(mcp))
        // `.layer(...)` wraps every route with `log_request`.
        .layer(axum::middleware::from_fn(log_request)))
}

/// What `auth.rs` needs, from our configuration. `auth.rs` doesn't read the
/// config itself, so that it doesn't depend on the rest of the app.
fn auth_settings(config: &AuthConfig) -> AuthSettings {
    use std::time::Duration;
    AuthSettings {
        issuer: config.issuer.clone(),
        jwks_uri: config.jwks_uri.clone(),
        resource: config.resource.clone(),
        resource_name: "MyShelf".to_string(),
        keys_max_age: Duration::from_secs(config.keys_max_age_secs),
        keys_min_refresh_interval: Duration::from_secs(config.keys_min_refresh_interval_secs),
        http_timeout: Duration::from_secs(config.http_timeout_secs),
    }
}

/// Builds the MCP-over-HTTP service serving `MyShelf`'s tools.
fn mcp_service(config: &Config, db: Db) -> StreamableHttpService<MyShelf, NeverSessionManager> {
    StreamableHttpService::new(
        // 1) A *factory closure* (`|| ...` is an anonymous function with no args).
        //    It is called to create a handler for each request. It wraps the
        //    handler in `Ok` because creation is allowed to fail. `move` hands
        //    `db` to the closure, which gives each handler a clone (the same
        //    connection pool).
        move || Ok(MyShelf::new(db.clone())),
        // 2) The session manager, wrapped in `Arc` so it can be shared across threads.
        //    Here: none (stateless).
        Arc::new(NeverSessionManager::default()),
        // 3) Transport settings:
        //    - `legacy_session_mode(false)`: don't use the old session-based protocol.
        //    - `allowed_hosts`: the default accepts localhost only, which would
        //      reject every request once deployed behind a public hostname.
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_allowed_hosts(config.allowed_hosts.clone()),
    )
}

/// Middleware: logs one line per HTTP request once its response is ready.
///
/// `next.run(request)` passes the request on to the route and gives back its
/// response, so the code around it runs before and after every handler.
async fn log_request(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    let status = response.status().as_u16();
    // Time until the response headers are ready. For streamed MCP replies the
    // body may still be in flight.
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    // `%x` logs `x` with its `Display` (user-facing) format.
    tracing::info!(%method, path, status, duration_ms, "request");
    response
}
