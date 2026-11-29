//! Tests of what only the `myshelf` program does, so they run the compiled
//! binary: refusing to start without login configured, JSON logs on stdout,
//! and stopping cleanly on a signal. Everything else is tested in the test
//! process (see `support.rs`), which is simpler and faster.

use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::Value;
use tokio::process::{Child, Command};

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

/// A running server process.
struct Server {
    child: Child,
    addr: std::net::SocketAddr,
}

impl Server {
    /// Starts the server on a free port and waits until it accepts connections.
    async fn start() -> Self {
        // Ask the OS for a free port (binding to port 0), then release it for
        // the server: it must be told its port before it starts.
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let child = myshelf()
            .env("MYSHELF_LISTEN_ADDRESS", addr.to_string())
            // The provider is only contacted to check a token, never here.
            .env("MYSHELF_AUTH__ISSUER", "https://provider.invalid")
            .env("MYSHELF_AUTH__JWKS_URI", "https://provider.invalid/jwks")
            .env("MYSHELF_AUTH__RESOURCE", format!("http://{addr}/mcp"))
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
                return Self { child, addr };
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("server did not start listening on {addr}");
    }

    /// Sends `signal` (e.g. `"INT"`), then returns how the server exited and
    /// what it logged. Panics if it is still running after 5 s.
    ///
    /// A graceful exit also matters for coverage: a process that exits writes
    /// its coverage data, a killed one cannot. We shell out to `kill` because
    /// sending a signal from Rust needs `unsafe` (denied in this project) or a
    /// dependency.
    async fn stop(self, signal: &str) -> Output {
        let pid = self.child.id().unwrap().to_string();
        Command::new("kill")
            .args([&format!("-{signal}"), &pid])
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

/// SIGTERM (what the platform sends) stops the server cleanly, and the logs
/// are JSON lines covering startup, each request and shutdown.
#[tokio::test]
async fn json_logs_cover_startup_requests_and_shutdown() {
    let server = Server::start().await;
    reqwest::get(format!("http://{}/health", server.addr))
        .await
        .unwrap();
    let output = server.stop("TERM").await;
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

/// Ctrl-C (SIGINT) must stop the server cleanly, like SIGTERM does.
#[tokio::test]
async fn sigint_stops_server_gracefully() {
    let output = Server::start().await.stop("INT").await;
    assert!(output.status.success(), "{output:?}");
}
