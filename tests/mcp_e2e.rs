//! End-to-end test of the MCP endpoint (`/mcp`) and its `hello_me` tool:
//! talks to the real server binary as a logged-in MCP client over HTTP. Login
//! itself is tested in `auth.rs`.
//!
//! WHY end-to-end: unit tests can't catch wiring mistakes (wrong route, broken
//! session handling, tool not registered). Here we exercise exactly what a real
//! client like Claude would do: connect, discover tools, call one.
//!
//! The server/client setup lives in `common/mod.rs`. Since `myshelf` is a binary
//! (no library), we can't import its code; we run the compiled program instead.

mod common;

use common::{FakeProvider, TestServer};
// The request-parameters type for "call a tool" (tool name + arguments).
use rmcp::model::CallToolRequestParams;

// `#[tokio::test]` is like `#[test]` but starts an async runtime around the test,
// so we can use `.await`. The client library is async, hence we need it.
#[tokio::test]
async fn hello_me_tool_works_end_to_end() {
    // Kept alive until the end of the test; dropping it kills the server.
    let provider = FakeProvider::start().await;
    let server = TestServer::start_with_auth(&provider).await;
    let client = server.connect(&provider).await;

    // STEP 1 - discovery: ask the server which tools it offers (MCP `tools/list`).
    // `_all_` follows pagination so we get every tool, not just the first page.
    let tools = client.list_all_tools().await.expect("list_tools failed");
    // Check that our tool is advertised. `any` returns true if at least one tool
    // has the right name. The second argument is the failure message; `{tools:?}`
    // prints the whole list in debug format to show what was actually returned.
    assert!(
        tools.iter().any(|t| t.name == "hello_me"),
        "tools: {tools:?}"
    );

    // STEP 2 - invocation: call the tool (MCP `tools/call`) by name. `hello_me`
    // takes no arguments from the AI (the user comes from the token), so we only
    // pass the name.
    let result = client
        .call_tool(CallToolRequestParams::new("hello_me"))
        .await
        .expect("call_tool failed");
    // MCP distinguishes "the call failed at protocol level" (the `expect` above)
    // from "the tool ran but reported an error" (`is_error`). We want the latter
    // to be false. `Some(false)` because the field is optional (`Option<bool>`) and
    // the server sets it explicitly.
    assert_eq!(result.is_error, Some(false));
    // A tool result is a list of content items (text, image, ...). We take the
    // first one, require it to be text (`as_text()` returns `None` otherwise),
    // and copy the string out.
    let text = result.content[0]
        .as_text()
        .expect("text content")
        .text
        .clone();
    // The real check: the server returned exactly what `hello_me` should say,
    // for the user the fake provider logged in.
    let issuer = provider.issuer();
    assert_eq!(
        text,
        format!("Hello, user-123! You are logged in to MyShelf (identity provider: {issuer}).")
    );

    // Politely close the MCP session. `.ok()` ignores any error: the test already
    // passed, and the server is killed when `server` is dropped.
    client.cancel().await.ok();
}

/// Without login configured, the server refuses to start, so `/mcp` is never
/// served without a token by mistake.
#[test]
fn server_does_not_start_without_auth_config() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_myshelf"))
        // No config file, and no `MYSHELF_AUTH__*` the developer may have set.
        .env("MYSHELF_CONFIG", "/nonexistent/myshelf.toml")
        .env_remove("MYSHELF_AUTH__ISSUER")
        .env_remove("MYSHELF_AUTH__RESOURCE")
        .output()
        .expect("failed to run server");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("missing field `auth`"), "stderr: {stderr}");
}

/// The platform's liveness probe: `/health` must answer 200 "ok".
#[tokio::test]
async fn health_route_answers_ok() {
    let server = TestServer::start().await;
    let response = server.http_get("/health").await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert!(response.ends_with("ok"), "response: {response}");
}

/// Ctrl-C (SIGINT) must stop the server cleanly, like SIGTERM does.
#[tokio::test]
async fn sigint_stops_server_gracefully() {
    let mut server = TestServer::start().await;
    assert!(
        server.stop_with("INT"),
        "server did not exit cleanly on SIGINT"
    );
}
