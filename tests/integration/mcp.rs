//! End-to-end tests of the MCP endpoint (`/mcp`) and its `hello_me` tool:
//! talks to the server as a logged-in MCP client over HTTP. Login itself is
//! tested in `auth.rs`.
//!
//! WHY end-to-end: unit tests can't catch wiring mistakes (wrong route, broken
//! session handling, tool not registered). Here we exercise exactly what a real
//! client like Claude would do: connect, discover tools, call one.
//!
//! The server/client setup lives in `support.rs`.

use crate::provider::FakeProvider;
use crate::support::{Client, TestServer};
// The request-parameters type for "call a tool" (tool name + arguments), and
// what a call returns.
use rmcp::model::{CallToolRequestParams, CallToolResult};
use sqlx::{AssertSqlSafe, ConnectOptions, PgPool};
use uuid::Uuid;

/// Calls `hello_me` (MCP `tools/call`): it takes no arguments from the AI (the
/// user comes from the token), so we only pass the name.
async fn hello_me(client: &Client) -> CallToolResult {
    client
        .call_tool(CallToolRequestParams::new("hello_me"))
        .await
        .expect("call_tool failed")
}

/// The text of a tool result. A tool result is a list of content items (text,
/// image, ...): we take the first one and require it to be text (`as_text()`
/// returns `None` otherwise).
fn text(result: &CallToolResult) -> &str {
    &result.content[0].as_text().expect("text content").text
}

/// The `MyShelf` user id in a `hello_me` greeting ("... as user <id> (...").
fn user_id(greeting: &str) -> Uuid {
    let (_, rest) = greeting.split_once(" as user ").expect(greeting);
    let (id, _) = rest.split_once(' ').expect(greeting);
    id.parse().expect(greeting)
}

/// Runs `sql` in `db`, a query returning one number (e.g. `SELECT count(*) ...`).
async fn count(db: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

/// The user stored for the identity `subject` at `issuer`, if any.
async fn stored_user_id(db: &PgPool, issuer: &str, subject: &str) -> Option<Uuid> {
    sqlx::query_scalar("SELECT user_id FROM user_identities WHERE issuer = $1 AND subject = $2")
        .bind(issuer)
        .bind(subject)
        .fetch_optional(db)
        .await
        .unwrap()
}

/// Deletes `db`'s database, closing the app's connections to it: an outage,
/// as far as the app can tell. Done from the server's `postgres` database, as
/// a database can't delete itself.
async fn delete_database(db: &PgPool) {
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

// `#[sqlx::test]` is like `#[test]` but starts an async runtime around the test,
// so we can use `.await` (the client library is async), and gives it an empty
// database (see `main.rs`).
#[sqlx::test(migrations = false)]
async fn hello_me_tool_works_end_to_end(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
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

    // STEP 2 - invocation: call the tool (MCP `tools/call`) by name.
    let result = hello_me(&client).await;
    // MCP distinguishes "the call failed at protocol level" (the `expect` in
    // `hello_me`) from "the tool ran but reported an error" (`is_error`). We
    // want the latter to be false. `Some(false)` because the field is optional
    // (`Option<bool>`) and the server sets it explicitly.
    assert_eq!(result.is_error, Some(false));
    // The real check: the server returned exactly what `hello_me` should say,
    // for the user the fake provider logged in: tools know who is calling, and
    // their first call created their MyShelf account.
    let greeting = text(&result);
    let id = user_id(greeting);
    let issuer = provider.issuer();
    assert_eq!(
        greeting,
        format!(
            "Hello, user-123! You are logged in to MyShelf as user {id} (identity provider: {issuer})."
        )
    );
    let stored = stored_user_id(&db, &issuer, "user-123").await;
    assert_eq!(stored, Some(id));

    // Politely close the MCP session. `.ok()` ignores any error: the test already
    // passed.
    client.cancel().await.ok();
}

/// Each account at the identity provider is one `MyShelf` user: the same one on
/// every call, a different one for another account.
#[sqlx::test(migrations = false)]
async fn each_identity_is_one_user(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let alice = server.connect_as(&provider, "alice").await;
    let bob = server.connect_as(&provider, "bob").await;

    let alice_id = user_id(text(&hello_me(&alice).await));
    let bob_id = user_id(text(&hello_me(&bob).await));
    assert_ne!(alice_id, bob_id);
    // Again, from a new connection: same user.
    let alice_again = server.connect_as(&provider, "alice").await;
    assert_eq!(user_id(text(&hello_me(&alice_again).await)), alice_id);

    assert_eq!(count(&db, "SELECT count(*) FROM users").await, 2);
}

/// A new user's first requests can arrive at the same time (an AI app often
/// sends several): they must all get the same, single, `MyShelf` user.
#[sqlx::test(migrations = false)]
async fn concurrent_first_calls_create_one_user(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;

    // `peer()` is the handle that sends requests; clones share the connection.
    let mut calls = tokio::task::JoinSet::new();
    for _ in 0..10 {
        let peer = client.peer().clone();
        calls.spawn(async move {
            let result = peer
                .call_tool(CallToolRequestParams::new("hello_me"))
                .await
                .expect("call_tool failed");
            user_id(text(&result))
        });
    }
    let ids = calls.join_all().await;
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");

    // No other user left behind by the requests that lost the race.
    assert_eq!(count(&db, "SELECT count(*) FROM users").await, 1);
    assert_eq!(count(&db, "SELECT count(*) FROM user_identities").await, 1);
}

/// When the database is down, the tool says so to the AI (a tool error, which
/// it can relay to the user) instead of failing the request, and the server
/// stays up. The outage: the database is deleted, which also cuts the app's
/// connections to it.
#[sqlx::test(migrations = false)]
async fn database_outage_is_reported_as_a_tool_error(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    delete_database(&db).await;

    let result = hello_me(&client).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        text(&result),
        "MyShelf's storage is unavailable right now, try again later."
    );
    assert_eq!(server.get("/health").await.status(), 200);
}
