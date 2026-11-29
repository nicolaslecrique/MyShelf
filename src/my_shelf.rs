// The MyShelf MCP server: the type that holds our tools and its tool router.

// `tool` and `tool_router` are *macros* (code that writes code at compile time).
// They save us from hand-writing the MCP plumbing (tool listing, JSON schemas,
// request dispatch).
use rmcp::{ServerHandler, tool, tool_handler, tool_router};

use crate::auth::AuthUser;

// `#[derive(Clone)]` auto-generates a `.clone()` method. The MCP service creates a
// fresh server handler per request (see the closure in `mcp_service`, `lib.rs`), and the macros
// require the type to be cloneable.
#[derive(Clone)]
// A "unit struct": a struct with no fields. We have no state yet (no database etc.).
// This is the type that *is* our MCP server; its `#[tool]` methods become MCP tools.
pub struct MyShelf;

// `#[tool_router]` is applied to an `impl` block (where methods are defined). It
// scans the methods marked `#[tool]` and generates a router mapping tool names to
// methods.
// Every tool is behind login: the login middleware (`Auth::protect` in
// `auth.rs`) has already checked the access token.
#[tool_router]
impl MyShelf {
    // Clippy pedantic warns when a method takes `&self` but never uses it, and
    // when an argument is taken by value but only read. The macro needs this
    // exact signature anyway, so we silence both warnings.
    // Keep this `allow` above the `///` comment: rmcp drops the description if
    // another attribute comes after it.
    #[allow(clippy::unused_self, clippy::needless_pass_by_value)]
    // `///` is a *doc comment*. rmcp reuses it as the tool's description, which
    // is sent to the AI client so it knows WHEN to call this tool. So write
    // these for the model, not just for humans.
    /// Greet the logged-in user, confirming `MyShelf` knows who they are.
    // Marks this method as an MCP tool. The tool name defaults to the function
    // name (`hello_me`).
    #[tool]
    // `fn` declares a function. `&self` = borrow the instance read-only (no
    // ownership taken). `user: AuthUser`: rmcp fills this parameter from the
    // request (see `FromContextPart` in `auth.rs`), it is not an argument the AI
    // sends. `-> String` is the return type; rmcp converts it into an MCP text
    // response. No `;` or `return` on the last line: in Rust the final
    // expression of a block is its return value.
    fn hello_me(&self, user: AuthUser) -> String {
        // `format!` builds an owned `String`, filling each `{}` with the next
        // argument.
        format!(
            "Hello, {}! You are logged in to MyShelf (identity provider: {}).",
            user.subject, user.issuer
        )
    }
}

// Implements rmcp's `ServerHandler` trait, i.e. the glue that answers MCP
// requests like "list tools"/"call tool", using the router above. Without this,
// `MyShelf` would be a plain struct that MCP clients can't talk to.
// `name` is how the server introduces itself to AI apps. The version sent with
// it is the one in `Cargo.toml`.
#[tool_handler(name = "MyShelf")]
impl ServerHandler for MyShelf {}
