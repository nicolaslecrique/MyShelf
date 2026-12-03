//! Tests of what only the `myshelf` program does, so they run the compiled
//! binary: refusing to start without login configured or without its
//! database, JSON logs on stdout, and stopping cleanly on a signal. Everything else is tested in the test
//! process (see `support.rs`), which is simpler and faster.

use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::Value;
use tokio::process::{Child, Command};

use crate::database::TestDatabase;

/// The binary, with no config file, so that a developer's local `myshelf.toml`
/// (e.g. `log_filter = "trace"`) can't change the tests' behaviour.
///
/// `env!("CARGO_BIN_EXE_myshelf")` is resolved at compile time by Cargo: it's the
/// path to the freshly built binary, so we always test the current code.
fn myshelf() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_myshelf"));
    command.env("MYSHELF_CONFIG", "/nonexistent/myshelf.toml");
    command
}

/// A free local address: bind port 0 (the OS picks a free port), then release
/// it. Nothing listens there until someone binds it again.
fn free_address() -> std::net::SocketAddr {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

/// The binary, configured with every required setting. The provider is only
/// contacted to check a token, which these tests never send.
fn configured_myshelf(addr: std::net::SocketAddr, database_url: &str) -> Command {
    let mut command = myshelf();
    command
        .env("MYSHELF_LISTEN_ADDRESS", addr.to_string())
        .env("MYSHELF_AUTH__ISSUER", "https://provider.invalid")
        .env("MYSHELF_AUTH__JWKS_URI", "https://provider.invalid/jwks")
        .env("MYSHELF_AUTH__RESOURCE", format!("http://{addr}/mcp"))
        .env("MYSHELF_DATABASE__URL", database_url);
    command
}

/// A running server process.
struct Server {
    child: Child,
    addr: std::net::SocketAddr,
    /// Kept until the server is stopped.
    _database: TestDatabase,
}

impl Server {
    /// Starts the server on a free port and waits until it accepts connections.
    async fn start() -> Self {
        let database = TestDatabase::create().await;
        // The server must be told its port before it starts.
        let addr = free_address();
        let child = configured_myshelf(addr, database.url())
            // Logs are collected by `stop`. A pipe is fine here: these tests
            // log a few lines, far below what fills one.
            .stdout(Stdio::piped())
            // If the test fails before `stop`, the process is killed rather
            // than left running.
            .kill_on_drop(true)
            .spawn()
            .expect("failed to start server");
        // Starting the process is not the same as the server being ready, so
        // poll for up to 10 s.
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(addr).await.is_ok() {
                return Self {
                    child,
                    addr,
                    _database: database,
                };
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("server did not start listening on {addr}");
    }

    /// Sends SIGTERM, then returns how the server exited and what it logged.
    /// Panics if it is still running after 5 s.
    ///
    /// A graceful exit also matters for coverage: a process that exits writes
    /// its coverage data, a killed one cannot. We shell out to `kill` because
    /// sending a signal from Rust needs `unsafe` (denied in this project) or a
    /// dependency.
    async fn stop(self) -> Output {
        let pid = self.child.id().unwrap().to_string();
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.child.wait_with_output())
            .await
            .expect("server still running 5 s after the signal")
            .unwrap()
    }
}

/// Parses JSON log lines and returns the first one whose `message` is `message`.
fn find_event(logs: &str, message: &str) -> Value {
    logs.lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("log line is not JSON"))
        .find(|event| event["message"] == message)
        .unwrap_or_else(|| panic!("no {message:?} event in logs:\n{logs}"))
}

/// Without login configured, the server refuses to start, so `/mcp` is never
/// served without a token by mistake.
#[tokio::test]
async fn server_does_not_start_without_auth_config() {
    let output = myshelf()
        // No `MYSHELF_AUTH__*` the developer may have set.
        .env_remove("MYSHELF_AUTH__ISSUER")
        .env_remove("MYSHELF_AUTH__JWKS_URI")
        .env_remove("MYSHELF_AUTH__RESOURCE")
        .output()
        .await
        .expect("failed to run server");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("missing field `auth`"), "stderr: {stderr}");
}

/// A server that can't reach its database doesn't start (and its platform
/// reports it), rather than failing every request.
#[tokio::test]
async fn server_does_not_start_without_its_database() {
    let nothing_there = free_address();
    let output = configured_myshelf(
        free_address(),
        &format!("postgres://myshelf:myshelf@{nothing_there}/myshelf"),
    )
    // Gives up after 1 s instead of the default 30.
    .env("MYSHELF_DATABASE__ACQUIRE_TIMEOUT_SECS", "1")
    .output()
    .await
    .expect("failed to run server");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("database:"), "stderr: {stderr}");
}

/// SIGTERM (what the platform sends) stops the server cleanly, and the logs
/// are JSON lines covering startup, each request and shutdown.
#[tokio::test]
async fn json_logs_cover_startup_requests_and_shutdown() {
    let server = Server::start().await;
    reqwest::get(format!("http://{}/health", server.addr))
        .await
        .unwrap();
    let output = server.stop().await;
    assert!(output.status.success(), "{output:?}");
    let logs = String::from_utf8(output.stdout).unwrap();

    let starting = find_event(&logs, "starting");
    assert_eq!(starting["level"], "INFO");
    assert!(starting["version"].is_string(), "{starting}");

    find_event(&logs, "listening");

    let request = find_event(&logs, "request");
    assert_eq!(request["method"], "GET");
    assert_eq!(request["path"], "/health");
    assert_eq!(request["status"], 200);
    assert!(request["duration_ms"].is_f64(), "{request}");

    assert_eq!(
        find_event(&logs, "shutting down, finishing in-flight requests")["signal"],
        "SIGTERM"
    );
    find_event(&logs, "stopped");
}
