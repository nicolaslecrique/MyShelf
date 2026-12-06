// The MyShelf MCP server: the type that holds our tools and its tool router.

// `tool` and `tool_router` are *macros* (code that writes code at compile time).
// They save us from hand-writing the MCP plumbing (tool listing, JSON schemas,
// request dispatch).
use rmcp::{ServerHandler, tool, tool_handler, tool_router};

use crate::auth::AuthUser;
use crate::db::Db;

// `#[derive(Clone)]` auto-generates a `.clone()` method. The MCP service creates a
// fresh server handler per request (see the closure in `mcp_service`, `lib.rs`), and the macros
// require the type to be cloneable.
#[derive(Clone)]
// This is the type that *is* our MCP server; its `#[tool]` methods become MCP tools.
pub struct MyShelf {
    db: Db,
}

// `#[tool_router]` is applied to an `impl` block (where methods are defined). It
// scans the methods marked `#[tool]` and generates a router mapping tool names to
// methods.
// Every tool is behind login: the login middleware (`Auth::protect` in
// `auth.rs`) has already checked the access token.
#[tool_router]
impl MyShelf {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    // Clippy pedantic warns when an argument is taken by value but only read.
    // The macro needs this exact signature anyway, so we silence the warning.
    // Keep this `allow` above the `///` comment: rmcp drops the description if
    // another attribute comes after it.
    #[allow(clippy::needless_pass_by_value)]
    // `///` is a *doc comment*. rmcp reuses it as the tool's description, which
    // is sent to the AI client so it knows WHEN to call this tool. So write
    // these for the model, not just for humans.
    /// Greet the logged-in user, confirming `MyShelf` knows who they are.
    // Marks this method as an MCP tool. The tool name defaults to the function
    // name (`hello_me`).
    #[tool]
    // `async fn`: it waits on the database. `&self` = borrow the instance
    // read-only (no ownership taken). `user: AuthUser`: rmcp fills this
    // parameter from the request (see `FromContextPart` in `auth.rs`), it is not
    // an argument the AI sends. rmcp turns the `Result` into an MCP text
    // response: `Err` marks it as a tool error (`is_error`), which the AI reads,
    // as opposed to a protocol error.
    async fn hello_me(&self, user: AuthUser) -> Result<String, String> {
        // The first call of a new user creates their MyShelf account.
        let user_id = self
            .db
            .get_or_create_user(&user.issuer, &user.subject)
            .await
            .map_err(storage_unavailable)?;
        // `format!` builds an owned `String`, filling each `{}` with the next
        // argument (or the variable named inside the braces).
        Ok(format!(
            "Hello, {}! You are logged in to MyShelf as user {user_id} (identity provider: {}).",
            user.subject, user.issuer
        ))
    }
}

/// What a tool tells the AI when the database fails. The details are only
/// logged: they are of no use to the AI, and may say more than it should know.
// By value: it is called as `.map_err(storage_unavailable)`.
#[allow(clippy::needless_pass_by_value)]
fn storage_unavailable(error: sqlx::Error) -> String {
    tracing::error!(%error, "database error");
    "MyShelf's storage is unavailable right now, try again later.".to_string()
}

// Implements rmcp's `ServerHandler` trait, i.e. the glue that answers MCP
// requests like "list tools"/"call tool", using the router above. Without this,
// `MyShelf` would be a plain struct that MCP clients can't talk to.
// `name` is how the server introduces itself to AI apps. The version sent with
// it is the one in `Cargo.toml`.
#[tool_handler(name = "MyShelf")]
impl ServerHandler for MyShelf {}
