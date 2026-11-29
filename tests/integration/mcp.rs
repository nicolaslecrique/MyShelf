//! End-to-end test of the MCP endpoint (`/mcp`) and its `hello_me` tool:
//! talks to the server as a logged-in MCP client over HTTP. Login itself is
//! tested in `auth.rs`.
//!
//! WHY end-to-end: unit tests can't catch wiring mistakes (wrong route, broken
//! session handling, tool not registered). Here we exercise exactly what a real
//! client like Claude would do: connect, discover tools, call one.
//!
//! The server/client setup lives in `support.rs`.

use crate::provider::FakeProvider;
use crate::support::TestServer;
// The request-parameters type for "call a tool" (tool name + arguments).
use rmcp::model::CallToolRequestParams;

// `#[tokio::test]` is like `#[test]` but starts an async runtime around the test,
// so we can use `.await`. The client library is async, hence we need it.
#[tokio::test]
async fn hello_me_tool_works_end_to_end() {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider).await;
    let client = server.connect(&provider).await;

    // The server introduced itself when the client connected: AI apps show this
    // name and version to users.
    let info = client.peer_info().expect("peer info");
    let server_info = info.server_info.as_ref().expect("server info");
    assert_eq!(server_info.name, "MyShelf");
    assert_eq!(server_info.version, env!("CARGO_PKG_VERSION"));

    // STEP 1 - discovery: ask the server which tools it offers (MCP `tools/list`).
    // `_all_` follows pagination so we get every tool, not just the first page.
    let tools = client.list_all_tools().await.expect("list_tools failed");
    // Check that our tool is advertised, with the description that tells the AI
    // when to call it. `find` returns the first tool with the right name. In the
    // failure message, `{tools:?}` prints the whole list in debug format to show
    // what was actually returned.
    let tool = tools.iter().find(|t| t.name == "hello_me");
    assert_eq!(
        tool.and_then(|t| t.description.as_deref()),
        Some("Greet the logged-in user, confirming `MyShelf` knows who they are."),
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
    // for the user the fake provider logged in: tools know who is calling.
    let issuer = provider.issuer();
    assert_eq!(
        text,
        format!("Hello, user-123! You are logged in to MyShelf (identity provider: {issuer}).")
    );

    // Politely close the MCP session. `.ok()` ignores any error: the test already
    // passed.
    client.cancel().await.ok();
}
